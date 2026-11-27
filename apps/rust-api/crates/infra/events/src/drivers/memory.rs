//! [`MemoryOutbox`]: the in-process driver of unit tests. It keeps what was published in a list,
//! so a test asserts publications synchronously without Postgres, and relays into any queue like
//! the outbox does. It does not join the transaction: an event published in one that rolls back
//! stays recorded.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use tokio::sync::Notify;

use rb_infra_queue::{BoxFuture, Queue};
use rb_kernel_db::Tx;

use crate::{BATCH_SIZE, Event, EventsError, Outbox, Publisher, Router, Routes, check_topic};

#[derive(Debug, Clone)]
struct Stored {
    event: Event,
    relayed_at: Option<DateTime<Utc>>,
}

/// The in-memory [`Outbox`].
#[derive(Default)]
pub struct MemoryOutbox {
    routes: Routes,
    queue: Option<Arc<dyn Queue>>,
    wake: Notify,
    rows: Mutex<Vec<Stored>>,
}

impl std::fmt::Debug for MemoryOutbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryOutbox")
            .field("routes", &self.routes)
            .finish_non_exhaustive()
    }
}

impl MemoryOutbox {
    /// An empty outbox whose relay enqueues into `queue` (`None` when a test only reads
    /// [`Self::published`]).
    pub fn new(queue: Option<Arc<dyn Queue>>) -> Self {
        Self {
            queue,
            ..Self::default()
        }
    }

    /// Records an event without a transaction (what [`Publisher::publish`] does, for a test that
    /// has no `Tx`).
    pub fn record(&self, topic: &str, payload: serde_json::Value) -> Result<(), EventsError> {
        check_topic(topic)?;
        let event = Event {
            id: rb_kernel_core::ids::new_string(),
            topic: topic.to_owned(),
            payload,
            created_at: Utc::now(),
        };
        self.lock().push(Stored {
            event,
            relayed_at: None,
        });
        self.wake.notify_one();
        Ok(())
    }

    /// The events of `topic` in publish order (every topic when `topic` is empty).
    pub fn published(&self, topic: &str) -> Vec<Event> {
        self.lock()
            .iter()
            .filter(|r| topic.is_empty() || r.event.topic == topic)
            .map(|r| r.event.clone())
            .collect()
    }

    /// The routes [`crate::listen`] fills.
    pub fn routes(&self) -> &Routes {
        &self.routes
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Stored>> {
        self.rows.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Publisher for MemoryOutbox {
    fn publish<'a, 'c>(
        &'a self,
        _tx: &'a mut Tx<'c>,
        topic: &'a str,
        payload: serde_json::Value,
    ) -> BoxFuture<'a, Result<(), EventsError>> {
        Box::pin(std::future::ready(self.record(topic, payload)))
    }
}

impl Router for MemoryOutbox {
    fn route(&self, lane: &str, topic: &str) {
        self.routes.route(lane, topic);
    }
}

impl Outbox for MemoryOutbox {
    fn relay_once(&self) -> BoxFuture<'_, Result<usize, EventsError>> {
        Box::pin(async move {
            // Copy the batch out so no lock is held across an enqueue.
            let batch: Vec<Event> = self
                .lock()
                .iter()
                .filter(|r| r.relayed_at.is_none())
                .take(BATCH_SIZE)
                .map(|r| r.event.clone())
                .collect();
            let mut done = Vec::with_capacity(batch.len());
            for event in batch {
                match self.routes.enqueue(self.queue.as_deref(), &event).await {
                    Ok(()) => done.push(event.id),
                    Err(e) if e.is_closed() => return Err(e),
                    Err(e) => {
                        tracing::debug!(event = %event.id, error = %e, "events: memory relay failed");
                    }
                }
            }
            let now = Utc::now();
            let mut rows = self.lock();
            for r in rows.iter_mut().filter(|r| done.contains(&r.event.id)) {
                r.relayed_at = Some(now);
            }
            Ok(done.len())
        })
    }

    fn sweep(&self, before: DateTime<Utc>, limit: i64) -> BoxFuture<'_, Result<u64, EventsError>> {
        Box::pin(async move {
            let mut rows = self.lock();
            let mut n: u64 = 0;
            let limit = u64::try_from(limit).unwrap_or(0);
            rows.retain(|r| {
                let old = r.relayed_at.is_some_and(|t| t < before);
                if old && n < limit {
                    n += 1;
                    false
                } else {
                    true
                }
            });
            Ok(n)
        })
    }

    fn woken(&self) -> &Notify {
        &self.wake
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::testutil::{Mode, RecQueue};

    #[test]
    fn record_and_published() {
        let out = MemoryOutbox::new(None);
        out.record("a.one", serde_json::json!(1)).unwrap();
        out.record("a.two", serde_json::json!(2)).unwrap();
        out.record("a.one", serde_json::json!(3)).unwrap();
        let all = out.published("");
        assert_eq!(
            all.iter().map(|e| e.payload.clone()).collect::<Vec<_>>(),
            [1, 2, 3].map(|n| serde_json::json!(n))
        );
        let one = out.published("a.one");
        assert_eq!(one.len(), 2);
        assert_eq!(one[0].payload, serde_json::json!(1));
        assert_eq!(one[1].payload, serde_json::json!(3));
        assert!(out.published("a.none").is_empty());
        // ids are distinct v7 uuids
        assert_ne!(all[0].id, all[1].id);
        assert!(uuid::Uuid::parse_str(&all[0].id).is_ok());
        assert!(out.record("", serde_json::json!(0)).is_err());
    }

    #[tokio::test]
    async fn relay_once_marks_relayed() {
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = MemoryOutbox::new(Some(q.clone() as Arc<dyn Queue>));
        out.route("safety", "a.b");
        out.route("push", "a.b");
        out.record("a.b", serde_json::json!(1)).unwrap();
        out.record("a.unheard", serde_json::json!(2)).unwrap();
        assert_eq!(
            out.relay_once().await.unwrap(),
            2,
            "an event nobody listens to is relayed too"
        );
        assert_eq!(q.names().len(), 2, "one job per listening lane");
        assert_eq!(
            out.relay_once().await.unwrap(),
            0,
            "marked: not relayed twice"
        );
        assert_eq!(q.names().len(), 2);

        // a failing enqueue leaves the event unrelayed for the next call
        let q = Arc::new(RecQueue::new(Mode::FailOn("safety")));
        let out = MemoryOutbox::new(Some(q.clone() as Arc<dyn Queue>));
        out.route("safety", "a.b");
        out.record("a.b", serde_json::json!(1)).unwrap();
        assert_eq!(out.relay_once().await.unwrap(), 0);
        q.set(Mode::Ok);
        assert_eq!(out.relay_once().await.unwrap(), 1);

        // a closed queue is returned
        let q = Arc::new(RecQueue::new(Mode::Closed));
        let out = MemoryOutbox::new(Some(q as Arc<dyn Queue>));
        out.route("safety", "a.b");
        out.record("a.b", serde_json::json!(1)).unwrap();
        assert!(out.relay_once().await.unwrap_err().is_closed());
    }

    #[tokio::test]
    async fn sweep_respects_limit() {
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = MemoryOutbox::new(Some(q as Arc<dyn Queue>));
        for i in 0..5 {
            out.record("a.b", serde_json::json!(i)).unwrap();
        }
        // unrelayed events are never swept
        let future = Utc::now() + chrono::Duration::hours(1);
        assert_eq!(out.sweep(future, 10).await.unwrap(), 0);
        assert_eq!(out.published("").len(), 5);
        out.relay_once().await.unwrap();
        out.record("a.b", serde_json::json!("late")).unwrap(); // not relayed
        // relayed after `before`: kept
        assert_eq!(
            out.sweep(Utc::now() - chrono::Duration::hours(1), 10)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            out.sweep(future, 3).await.unwrap(),
            3,
            "bounded by the limit"
        );
        assert_eq!(out.published("").len(), 3);
        assert_eq!(out.sweep(future, 10).await.unwrap(), 2);
        assert_eq!(out.published("").len(), 1, "only the unrelayed one is left");
        assert_eq!(out.sweep(future, 0).await.unwrap(), 0);
    }
}
