//! [`Routes`]: the topic → lanes table a driver keeps, and the enqueue of one event.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use rb_infra_queue::{EnqueueOptions, Queue, QueueError};

use crate::{Event, EventsError, Router, job_id, job_name};

/// The concurrency-safe topic → lanes table; clones share it.
#[derive(Debug, Clone, Default)]
pub struct Routes {
    lanes: Arc<RwLock<BTreeMap<String, Vec<String>>>>,
}

impl Routes {
    pub fn new() -> Self {
        Self::default()
    }

    /// The lanes listening to `topic`.
    pub fn lanes(&self, topic: &str) -> Vec<String> {
        let lanes = self.lanes.read().unwrap_or_else(|e| e.into_inner());
        lanes.get(topic).cloned().unwrap_or_default()
    }

    /// Enqueues one job per lane listening to `event.topic` (none when nobody listens), each with
    /// the id `<lane>:on:<eventId>`. A closed queue is returned as is
    /// ([`EventsError::is_closed`]); other failures are joined into [`EventsError::Enqueue`].
    pub async fn enqueue(
        &self,
        queue: Option<&dyn Queue>,
        event: &Event,
    ) -> Result<(), EventsError> {
        let lanes = self.lanes(&event.topic);
        if lanes.is_empty() {
            tracing::debug!(topic = %event.topic, event = %event.id, "events: no listener");
            return Ok(());
        }
        let Some(queue) = queue else {
            return Err(EventsError::NoQueue);
        };
        let body = serde_json::to_value(event).map_err(|e| EventsError::Payload {
            topic: event.topic.clone(),
            reason: e.to_string(),
        })?;
        let mut errs = Vec::new();
        for lane in lanes {
            let name = job_name(&lane, &event.topic);
            let opts = EnqueueOptions::new().dedupe_id(job_id(&lane, &event.id));
            match queue.enqueue(&name, body.clone(), opts).await {
                Ok(_) => {}
                Err(QueueError::Closed) => return Err(EventsError::Queue(QueueError::Closed)),
                Err(e) => errs.push(format!("{name}: {e}")),
            }
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(EventsError::Enqueue(errs.join("; ")))
        }
    }
}

impl Router for Routes {
    fn route(&self, lane: &str, topic: &str) {
        let mut lanes = self.lanes.write().unwrap_or_else(|e| e.into_inner());
        let entry = lanes.entry(topic.to_owned()).or_default();
        if !entry.iter().any(|l| l == lane) {
            entry.push(lane.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::testutil::{Mode, RecQueue};
    use chrono::Utc;

    fn event(topic: &str) -> Event {
        Event {
            id: "e1".into(),
            topic: topic.into(),
            payload: serde_json::json!({ "k": 1 }),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn route_dedupes_lanes() {
        let r = Routes::new();
        assert!(r.lanes("a.b").is_empty());
        r.route("safety", "a.b");
        r.route("safety", "a.b");
        r.route("push", "a.b");
        r.route("push", "a.c");
        assert_eq!(r.lanes("a.b"), ["safety", "push"]);
        assert_eq!(r.lanes("a.c"), ["push"]);
        // clones share the table
        let c = r.clone();
        c.route("mail", "a.b");
        assert_eq!(r.lanes("a.b"), ["safety", "push", "mail"]);
    }

    #[tokio::test]
    async fn enqueue_one_job_per_lane() {
        let r = Routes::new();
        r.route("safety", "a.b");
        r.route("push", "a.b");
        let q = RecQueue::new(Mode::Ok);
        r.enqueue(Some(&q), &event("a.b")).await.unwrap();
        assert_eq!(q.names(), ["safety.on-a-b", "push.on-a-b"]);
        assert_eq!(q.ids(), ["safety:on:e1", "push:on:e1"]);
        // the job payload is the event, as JSON
        let body = q.jobs.lock().unwrap()[0].1.clone();
        assert_eq!(body["id"], "e1");
        assert_eq!(body["topic"], "a.b");
        assert_eq!(body["payload"], serde_json::json!({ "k": 1 }));
        assert!(body.get("createdAt").is_some());

        // nobody listens: nothing enqueued, and no queue is needed
        let q2 = RecQueue::new(Mode::Ok);
        r.enqueue(Some(&q2), &event("a.none")).await.unwrap();
        r.enqueue(None, &event("a.none")).await.unwrap();
        assert!(q2.names().is_empty());
        // listeners but no queue
        assert!(matches!(
            r.enqueue(None, &event("a.b")).await,
            Err(EventsError::NoQueue)
        ));
    }

    #[tokio::test]
    async fn enqueue_closed_and_joined_errors() {
        let r = Routes::new();
        r.route("safety", "a.b");
        r.route("push", "a.b");
        r.route("mail", "a.b");
        let closed = RecQueue::new(Mode::Closed);
        let err = r.enqueue(Some(&closed), &event("a.b")).await.unwrap_err();
        assert!(err.is_closed(), "{err}");

        let flaky = RecQueue::new(Mode::FailOn("push"));
        let err = r.enqueue(Some(&flaky), &event("a.b")).await.unwrap_err();
        assert!(
            matches!(&err, EventsError::Enqueue(m) if m.contains("push.on-a-b") && !m.contains("safety")),
            "{err}"
        );
        assert!(!err.is_closed());
        assert_eq!(
            flaky.names(),
            ["safety.on-a-b", "mail.on-a-b"],
            "the other lanes were still enqueued"
        );

        let both = RecQueue::new(Mode::FailOn("on-a-b"));
        let EventsError::Enqueue(m) = r.enqueue(Some(&both), &event("a.b")).await.unwrap_err()
        else {
            panic!("want Enqueue");
        };
        assert_eq!(m.matches("; ").count(), 2, "{m}");
    }
}
