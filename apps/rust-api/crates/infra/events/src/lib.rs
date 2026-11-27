//! `rb_infra_events`: domain events through a Postgres outbox.
//!
//! - [`Publisher::publish`] (or [`PublisherExt::publish_json`]) inserts one `outbox_events` row on
//!   the caller's [`Tx`], so the event commits or rolls back with the change that caused it; a
//!   failed insert returns its error, which fails the transaction.
//! - [`listen`] registers a module's listener of a topic on its own lane: the job
//!   [`job_name`]`(lane, topic)` (`<lane>.on-<topic-kebab>`) on the [`JobRegistry`],
//!   routed to the relay through a [`Router`] (the outbox).
//! - [`Relay`] runs in the worker role: every [`RELAY_INTERVAL`], and at once after a
//!   publishing commit of this process (`Tx::after_commit` wakes it), it claims a batch of
//!   unrelayed rows with `FOR UPDATE SKIP LOCKED`, enqueues one job per listening lane with the id
//!   [`job_id`]`(lane, event)` (`<lane>:on:<eventId>`, deduplicated by the queue), marks the rows
//!   relayed and records attempts and the last error of a row whose enqueue failed.
//! - [`register_sweep`] adds the daily retention sweep on the housekeeping lane.
//!
//! Delivery is at least once and once per deployment, in no promised order, so listeners are
//! idempotent. Domain events never travel on `pubsub`.
//!
//! Drivers: [`PostgresOutbox`] (feature `postgres`, the `outbox_events` table of the
//! migration `20261031132448_events_outbox.sql`) and [`MemoryOutbox`] (tests; it does
//! not join the transaction).
//!
//! # Example
//!
//! ```no_run
//! use std::sync::Arc;
//! use std::time::Duration;
//!
//! use rb_infra_events::{
//!     Outbox, PostgresOutbox, Publisher, PublisherExt, Relay, RELAY_INTERVAL, listen,
//!     register_sweep,
//! };
//! use rb_infra_queue::{JobError, JobRegistry, Queue, QueueService, WorkerConfig};
//! use rb_kernel_core::SystemClock;
//! use rb_kernel_db::{Db, DbOptions, in_tx};
//! use serde::{Deserialize, Serialize};
//!
//! // In the publishing module's `domain/events.rs` (re-exported from its `_port`).
//! const MESSAGE_SENT: &str = "chats.messageSent";
//! #[derive(Serialize, Deserialize)]
//! struct MessageSent {
//!     message_id: String,
//! }
//!
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! let db = Db::connect_lazy(&DbOptions::new("postgres://localhost/app"))?;
//! let queue = QueueService::memory();
//!
//! // `rb_app`: the outbox, its Deps handle and the routing it gives to the modules' `jobs()`.
//! let outbox = Arc::new(PostgresOutbox::new(
//!     db.clone(),
//!     Arc::new(queue.clone()) as Arc<dyn Queue>,
//! ));
//! let events: Arc<dyn Publisher> = outbox.clone();
//!
//! // A listening module's `jobs()`, on its own lane.
//! let mut registry = JobRegistry::new();
//! listen(
//!     &mut registry,
//!     &*outbox,
//!     "safety",
//!     MESSAGE_SENT,
//!     |payload: MessageSent, delivery| async move {
//!         if payload.message_id.is_empty() {
//!             return Err(JobError::permanent(format!("event {}: no message", delivery.event_id)));
//!         }
//!         Ok(())
//!     },
//! )?;
//! register_sweep(&mut registry, outbox.clone(), Arc::new(SystemClock))?;
//!
//! // The worker role: the queue workers, then the relay.
//! let workers = queue.start(registry, WorkerConfig::default())?;
//! let relay = Relay::new(outbox.clone() as Arc<dyn Outbox>, RELAY_INTERVAL).start();
//!
//! // A use case: the event commits with the change that caused it.
//! in_tx(&db, |tx| {
//!     Box::pin(async move {
//!         // ... the module's own writes on `tx` ...
//!         events
//!             .publish_json(tx, MESSAGE_SENT, &MessageSent { message_id: "m1".into() })
//!             .await
//!     })
//! })
//! .await?;
//!
//! // Shutdown: the queue drains first, then the relay stops.
//! workers.shutdown().await;
//! relay.shutdown(Duration::from_secs(5)).await;
//! # Ok(())
//! # }
//! ```

mod drivers;
mod listen;
mod relay;
mod routes;
#[cfg(test)]
mod testutil;

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use rb_infra_queue::{BoxFuture, HandlerOptions, JobError, JobRegistry, QueueError};
use rb_kernel_core::Clock;
use rb_kernel_db::{DbError, Tx};

pub use drivers::memory::MemoryOutbox;
#[cfg(feature = "postgres")]
pub use drivers::postgres::PostgresOutbox;
pub use listen::{Delivery, listen, listen_with};
pub use relay::{Relay, RelayHandle};
pub use routes::Routes;

/// Errors of the events component; converted into `AppError` at the `app` boundary.
#[derive(Debug, thiserror::Error)]
pub enum EventsError {
    #[error("events: empty topic")]
    EmptyTopic,
    #[error("events: {topic}: payload: {reason}")]
    Payload { topic: String, reason: String },
    #[error("events: no queue to relay into")]
    NoQueue,
    /// One or more listener jobs of an event could not be enqueued.
    #[error("events: enqueue: {0}")]
    Enqueue(String),
    #[error("events: queue: {0}")]
    Queue(#[from] QueueError),
    #[error("events: {0}")]
    Db(#[from] DbError),
}

impl EventsError {
    /// True when the queue is closed (shutdown): the relay stops quietly and its batch rolls back.
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Queue(QueueError::Closed))
    }
}

/// One stored domain event; it is also the payload of every listener job (same JSON, so both APIs
/// read each other's jobs during the port).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    /// UUID v7.
    pub id: String,
    /// `<module>.<pastTenseCamel>`.
    pub topic: String,
    pub payload: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

/// What a use case receives in `Deps` (as `Arc<dyn Publisher>`).
pub trait Publisher: Send + Sync {
    /// Stores `payload` under `topic` on `tx`: it commits or rolls back with the transaction. A
    /// failed insert returns its error, which fails the transaction.
    fn publish<'a, 'c>(
        &'a self,
        tx: &'a mut Tx<'c>,
        topic: &'a str,
        payload: serde_json::Value,
    ) -> BoxFuture<'a, Result<(), EventsError>>;
}

/// Typed helpers over any [`Publisher`]: `events.publish_json(tx, TOPIC, &payload)`.
pub trait PublisherExt: Publisher {
    /// Serializes `payload` and publishes it.
    fn publish_json<'a, 'c, P: Serialize + ?Sized>(
        &'a self,
        tx: &'a mut Tx<'c>,
        topic: &'a str,
        payload: &P,
    ) -> BoxFuture<'a, Result<(), EventsError>> {
        match serde_json::to_value(payload) {
            Ok(v) => self.publish(tx, topic, v),
            Err(e) => Box::pin(std::future::ready(Err(EventsError::Payload {
                topic: topic.to_owned(),
                reason: e.to_string(),
            }))),
        }
    }
}

impl<P: Publisher + ?Sized> PublisherExt for P {}

/// Records which lanes listen to a topic; [`listen`] routes through it.
pub trait Router: Send + Sync {
    /// Adds `lane` to the listeners of `topic`; a repeated route is kept once.
    fn route(&self, lane: &str, topic: &str);
}

/// A driver: the publisher, the routes and the relay's storage.
pub trait Outbox: Publisher + Router {
    /// Claims one batch of unrelayed events, enqueues each listener's job and marks the events
    /// relayed; returns how many it relayed. An event whose enqueue failed stays (its attempts
    /// and last error are recorded). A closed queue rolls the batch back
    /// ([`EventsError::is_closed`]).
    fn relay_once(&self) -> BoxFuture<'_, Result<usize, EventsError>>;

    /// Deletes at most `limit` events relayed before `before`; returns how many.
    fn sweep(&self, before: DateTime<Utc>, limit: i64) -> BoxFuture<'_, Result<u64, EventsError>>;

    /// Notified after a commit that published in this process (the relay's wake-up).
    fn woken(&self) -> &Notify;
}

/// How many events one relay transaction claims.
pub const BATCH_SIZE: usize = 100;
/// How often the relay looks for events published by other processes.
pub const RELAY_INTERVAL: Duration = Duration::from_secs(1);
/// How long a relayed event is kept.
pub const RETENTION: Duration = Duration::from_secs(7 * 24 * 3600);
/// Bounds one sweep run.
pub const SWEEP_LIMIT: i64 = 10_000;
/// The retention sweep job, on the housekeeping lane.
pub const JOB_SWEEP: &str = "housekeeping.events-outbox-sweep";
/// The id of the daily sweep schedule; ⛔ it never changes.
pub const SCHEDULE_SWEEP: &str = "housekeeping-events-outbox-sweep";
/// The sweep runs daily at 04:40 UTC.
pub const CRON_SWEEP: &str = "40 4 * * *";

/// The listener job of `lane` for `topic`: `<lane>.on-<topic-kebab>`, e.g.
/// `safety` + `chats.messageSent` = `safety.on-chats-message-sent`.
pub fn job_name(lane: &str, topic: &str) -> String {
    let mut out = String::with_capacity(lane.len() + topic.len() + 8);
    out.push_str(lane);
    out.push_str(".on-");
    for c in topic.chars() {
        if c == '.' {
            out.push('-');
        } else if c.is_uppercase() {
            out.push('-');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The id of `lane`'s job for one event: `<lane>:on:<eventId>`, so a relay that runs
/// twice adds no second waiting job.
pub fn job_id(lane: &str, event_id: &str) -> String {
    format!("{lane}:on:{event_id}")
}

/// Refuses an empty topic.
pub(crate) fn check_topic(topic: &str) -> Result<(), EventsError> {
    if topic.is_empty() {
        Err(EventsError::EmptyTopic)
    } else {
        Ok(())
    }
}

/// Binds the retention sweep of `outbox` on the housekeeping lane: the job
/// [`JOB_SWEEP`] deletes up to [`SWEEP_LIMIT`] events relayed more than [`RETENTION`] ago, on the
/// schedule [`SCHEDULE_SWEEP`] ([`CRON_SWEEP`]).
pub fn register_sweep(
    reg: &mut JobRegistry,
    outbox: Arc<dyn Outbox>,
    clock: Arc<dyn Clock>,
) -> Result<(), QueueError> {
    let retention = chrono::Duration::from_std(RETENTION).unwrap_or(chrono::Duration::MAX);
    reg.register_with(JOB_SWEEP, HandlerOptions::default(), move |_job| {
        let outbox = Arc::clone(&outbox);
        let before = clock.now() - retention;
        async move {
            let n = outbox
                .sweep(before, SWEEP_LIMIT)
                .await
                .map_err(|e| JobError::retry(e.to_string()))?;
            tracing::debug!(deleted = n, "events: outbox sweep");
            Ok(())
        }
    })?;
    reg.schedule(
        SCHEDULE_SWEEP,
        CRON_SWEEP,
        JOB_SWEEP,
        &serde_json::Value::Null,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use rb_kernel_core::FixedClock;

    #[test]
    fn job_name_kebabs_topic() {
        assert_eq!(
            job_name("safety", "chats.messageSent"),
            "safety.on-chats-message-sent"
        );
        assert_eq!(job_name("a", "users.registered"), "a.on-users-registered");
        assert_eq!(
            job_name("push", "store.subscriptionRenewedEarly"),
            "push.on-store-subscription-renewed-early"
        );
        // every produced name is a valid queue job name
        for (l, t) in [("safety", "chats.messageSent"), ("x", "a.bC")] {
            rb_infra_queue::validate_name(&job_name(l, t)).unwrap();
        }
    }

    #[test]
    fn job_id_format() {
        assert_eq!(job_id("safety", "0190-abc"), "safety:on:0190-abc");
    }

    #[test]
    fn publish_refuses_empty_topic() {
        assert!(matches!(check_topic(""), Err(EventsError::EmptyTopic)));
        assert!(check_topic("a.b").is_ok());
        let out = MemoryOutbox::new(None);
        assert!(matches!(
            out.record("", serde_json::json!(1)),
            Err(EventsError::EmptyTopic)
        ));
        assert!(out.published("").is_empty(), "nothing stored on refusal");
        assert!(EventsError::Queue(QueueError::Closed).is_closed());
        assert!(!EventsError::NoQueue.is_closed());
    }

    #[test]
    fn register_sweep_job_and_schedule() {
        let mut reg = JobRegistry::new();
        let out: Arc<dyn Outbox> = Arc::new(MemoryOutbox::new(None));
        register_sweep(&mut reg, out.clone(), Arc::new(FixedClock::new(Utc::now()))).unwrap();
        assert!(reg.names().any(|n| n == JOB_SWEEP));
        assert!(reg.check().is_ok());
        assert_eq!(JOB_SWEEP, "housekeeping.events-outbox-sweep");
        assert_eq!(SCHEDULE_SWEEP, "housekeeping-events-outbox-sweep");
        assert_eq!(CRON_SWEEP, "40 4 * * *");
        // twice is refused: handler and schedule are one registration
        assert!(register_sweep(&mut reg, out, Arc::new(FixedClock::new(Utc::now()))).is_err());
    }

    #[tokio::test]
    async fn sweep_job_deletes_old_relayed_events() {
        // The registered job sweeps what was relayed more than RETENTION before the clock.
        let out = Arc::new(MemoryOutbox::new(Some(Arc::new(
            crate::testutil::RecQueue::new(crate::testutil::Mode::Ok),
        ))));
        out.routes().route("l", "a.b");
        out.record("a.b", serde_json::json!(1)).unwrap();
        out.relay_once().await.unwrap();
        let later = Utc::now() + chrono::Duration::days(8);
        let mut reg = JobRegistry::new();
        register_sweep(&mut reg, out.clone(), Arc::new(FixedClock::new(later))).unwrap();
        let svc = rb_infra_queue::QueueService::memory();
        let w = svc
            .start(reg, rb_infra_queue::WorkerConfig::default())
            .unwrap();
        rb_infra_queue::Queue::enqueue(
            &svc,
            JOB_SWEEP,
            serde_json::Value::Null,
            Default::default(),
        )
        .await
        .unwrap();
        for _ in 0..100 {
            if out.published("").is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        w.shutdown().await;
        assert!(
            out.published("").is_empty(),
            "the sweep job removed the old relayed event"
        );
    }
}
