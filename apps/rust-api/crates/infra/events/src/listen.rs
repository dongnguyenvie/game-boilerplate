//! [`listen`]: a module's listener of a topic, as a queue job routed by the relay.

use std::future::Future;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;

use rb_infra_queue::{HandlerOptions, Job, JobError, JobRegistry, JobResult, QueueError};

use crate::{Event, Router, job_name};

/// What a listener learns about the event besides its payload: the event id is the natural key of
/// an idempotent listener (a stored marker, a unique key).
#[derive(Debug, Clone)]
pub struct Delivery {
    pub event_id: String,
    pub topic: String,
    pub created_at: DateTime<Utc>,
    /// 1 on the first run of the listener job.
    pub attempt: u32,
}

/// Registers `handler` as `lane`'s listener of `topic` with the default [`HandlerOptions`]; see
/// [`listen_with`].
pub fn listen<T, F, Fut, R>(
    reg: &mut JobRegistry,
    router: &R,
    lane: &str,
    topic: &str,
    handler: F,
) -> Result<(), QueueError>
where
    T: DeserializeOwned + Send + 'static,
    F: Fn(T, Delivery) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = JobResult> + Send + 'static,
    R: Router + ?Sized,
{
    listen_with(reg, router, lane, topic, HandlerOptions::default(), handler)
}

/// Registers `handler` as `lane`'s listener of `topic`: the job [`job_name`]`(lane, topic)` on
/// `reg`, routed to the relay through `router` (the outbox). Call it in the module's `jobs()`, on
/// the module's own lane. The handler receives the decoded payload; it answers like any job
/// ([`JobError::Retry`] to retry). An event or payload that does not decode fails permanently. A
/// second listener of one lane on one topic is refused ([`QueueError::DuplicateHandler`]).
pub fn listen_with<T, F, Fut, R>(
    reg: &mut JobRegistry,
    router: &R,
    lane: &str,
    topic: &str,
    opts: HandlerOptions,
    handler: F,
) -> Result<(), QueueError>
where
    T: DeserializeOwned + Send + 'static,
    F: Fn(T, Delivery) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = JobResult> + Send + 'static,
    R: Router + ?Sized,
{
    let handler = Arc::new(handler);
    let topic_owned: Arc<str> = Arc::from(topic);
    reg.register_with(&job_name(lane, topic), opts, move |job: Job| {
        let handler = Arc::clone(&handler);
        let topic = Arc::clone(&topic_owned);
        async move {
            let event: Event = serde_json::from_value(job.payload)
                .map_err(|e| JobError::permanent(format!("events: {topic}: {e}")))?;
            let payload: T = serde_json::from_value(event.payload)
                .map_err(|e| JobError::permanent(format!("events: {topic} {}: {e}", event.id)))?;
            let delivery = Delivery {
                event_id: event.id,
                topic: event.topic,
                created_at: event.created_at,
                attempt: job.attempt,
            };
            handler(payload, delivery).await
        }
    })?;
    router.route(lane, topic);
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::MemoryOutbox;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct P {
        n: u32,
    }

    async fn ok(_: P, _: Delivery) -> JobResult {
        Ok(())
    }

    #[test]
    fn listen_registers_and_routes() {
        let out = MemoryOutbox::new(None);
        let mut reg = JobRegistry::new();
        listen(&mut reg, &out, "safety", "chats.messageSent", ok).unwrap();
        listen(&mut reg, &out, "push", "chats.messageSent", ok).unwrap();
        assert_eq!(
            reg.names().collect::<Vec<_>>(),
            ["push.on-chats-message-sent", "safety.on-chats-message-sent"]
        );
        assert_eq!(out.routes().lanes("chats.messageSent"), ["safety", "push"]);
        assert!(reg.check().is_ok());
    }

    #[test]
    fn listen_refuses_duplicate() {
        let out = MemoryOutbox::new(None);
        let mut reg = JobRegistry::new();
        listen(&mut reg, &out, "safety", "a.b", ok).unwrap();
        assert!(matches!(
            listen(&mut reg, &out, "safety", "a.b", ok),
            Err(QueueError::DuplicateHandler(_))
        ));
        assert_eq!(out.routes().lanes("a.b"), ["safety"], "not routed twice");
        // an invalid lane is refused before routing
        assert!(matches!(
            listen(&mut reg, &out, "Bad Lane", "a.c", ok),
            Err(QueueError::InvalidName(_))
        ));
        assert!(out.routes().lanes("a.c").is_empty());
    }

    #[tokio::test]
    async fn listen_bad_payload_is_permanent() {
        // Run through a real memory queue: record what the handler saw, and the outcome through
        // the retry count (a permanent failure runs once even with many attempts).
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicU32, Ordering};
        let out = MemoryOutbox::new(None);
        let runs = Arc::new(AtomicU32::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut reg = JobRegistry::new();
        let (r2, s2) = (Arc::clone(&runs), Arc::clone(&seen));
        listen_with(
            &mut reg,
            &out,
            "safety",
            "a.b",
            HandlerOptions::default()
                .attempts(5)
                .backoff(std::time::Duration::from_millis(20)),
            move |p: P, d: Delivery| {
                let (r2, s2) = (Arc::clone(&r2), Arc::clone(&s2));
                async move {
                    r2.fetch_add(1, Ordering::SeqCst);
                    s2.lock()
                        .unwrap()
                        .push((p.n, d.event_id, d.topic, d.attempt));
                    Ok(())
                }
            },
        )
        .unwrap();
        let svc = rb_infra_queue::QueueService::memory();
        let w = svc
            .start(reg, rb_infra_queue::WorkerConfig::default())
            .unwrap();
        use rb_infra_queue::Queue;
        let ev = |payload: serde_json::Value| {
            serde_json::to_value(Event {
                id: "e1".into(),
                topic: "a.b".into(),
                payload,
                created_at: Utc::now(),
            })
            .unwrap()
        };
        // a good one reaches the handler with the delivery
        svc.enqueue(
            "safety.on-a-b",
            ev(serde_json::json!({ "n": 3 })),
            Default::default(),
        )
        .await
        .unwrap();
        // a payload of the wrong shape, and a body that is not an event, never reach it
        svc.enqueue(
            "safety.on-a-b",
            ev(serde_json::json!({ "n": "x" })),
            Default::default(),
        )
        .await
        .unwrap();
        svc.enqueue(
            "safety.on-a-b",
            serde_json::json!("not an event"),
            Default::default(),
        )
        .await
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        w.shutdown().await;
        assert_eq!(
            runs.load(Ordering::SeqCst),
            1,
            "bad ones are dead at once, not retried"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [(3, "e1".to_owned(), "a.b".to_owned(), 1)]
        );
    }
}
