//! The last N log events in memory, for the agent debug routes (`docs/debug.md`). Only a binary built
//! for debugging installs it ([`crate::LogOptions::ring`]); it records what passes the level filter.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value, json};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

/// One event: `seq` increases from 1 and never repeats.
#[derive(Debug, Clone)]
pub struct LogRecord {
    pub seq: u64,
    /// Unix ms.
    pub ts: i64,
    pub level: &'static str,
    pub target: String,
    pub message: String,
    pub fields: Map<String, Value>,
}

impl LogRecord {
    pub fn to_json(&self) -> Value {
        json!({
            "seq": self.seq,
            "ts": self.ts,
            "level": self.level,
            "target": self.target,
            "message": self.message,
            "fields": self.fields,
        })
    }

    fn matches(&self, q: &str) -> bool {
        self.message.contains(q)
            || self.target.contains(q)
            || self.fields.values().any(|v| match v {
                Value::String(s) => s.contains(q),
                other => other.to_string().contains(q),
            })
    }
}

struct Inner {
    seq: u64,
    buf: VecDeque<LogRecord>,
}

/// A bounded ring of [`LogRecord`]s. Cheap to clone (an `Arc`).
#[derive(Clone)]
pub struct LogRing {
    cap: usize,
    inner: Arc<Mutex<Inner>>,
}

impl LogRing {
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            cap,
            inner: Arc::new(Mutex::new(Inner {
                seq: 0,
                buf: VecDeque::with_capacity(cap),
            })),
        }
    }

    fn push(&self, mut r: LogRecord) {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.seq += 1;
        r.seq = g.seq;
        if g.buf.len() == self.cap {
            g.buf.pop_front();
        }
        g.buf.push_back(r);
    }

    /// Records after `since` that contain `q` (message, target or a field value), oldest first, at
    /// most `limit`. Also returns the newest `seq` in the ring, to pass as the next `since`.
    pub fn query(&self, since: u64, q: Option<&str>, limit: usize) -> (Vec<LogRecord>, u64) {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let out = g
            .buf
            .iter()
            .filter(|r| r.seq > since && q.is_none_or(|q| r.matches(q)))
            .take(limit)
            .cloned()
            .collect();
        (out, g.seq)
    }

    /// `{ "next": <seq>, "logs": [...] }`.
    pub fn query_json(&self, since: u64, q: Option<&str>, limit: usize) -> Value {
        let (logs, next) = self.query(since, q, limit);
        json!({ "next": next, "logs": logs.iter().map(LogRecord::to_json).collect::<Vec<_>>() })
    }

    /// The `tracing` layer that feeds this ring.
    pub fn layer(&self) -> RingLayer {
        RingLayer(self.clone())
    }
}

impl std::fmt::Debug for LogRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogRing")
            .field("cap", &self.cap)
            .finish_non_exhaustive()
    }
}

/// See [`LogRing::layer`].
pub struct RingLayer(LogRing);

#[derive(Default)]
struct Fields {
    message: String,
    map: Map<String, Value>,
}

impl Visit for Fields {
    fn record_str(&mut self, f: &Field, v: &str) {
        if f.name() == "message" {
            v.clone_into(&mut self.message);
        } else {
            self.map.insert(f.name().to_owned(), Value::from(v));
        }
    }
    fn record_i64(&mut self, f: &Field, v: i64) {
        self.map.insert(f.name().to_owned(), Value::from(v));
    }
    fn record_u64(&mut self, f: &Field, v: u64) {
        self.map.insert(f.name().to_owned(), Value::from(v));
    }
    fn record_bool(&mut self, f: &Field, v: bool) {
        self.map.insert(f.name().to_owned(), Value::from(v));
    }
    fn record_f64(&mut self, f: &Field, v: f64) {
        self.map.insert(f.name().to_owned(), Value::from(v));
    }
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        let mut s = String::new();
        let _ = write!(s, "{v:?}");
        if f.name() == "message" {
            self.message = s;
        } else {
            self.map.insert(f.name().to_owned(), Value::from(s));
        }
    }
}

impl<S: Subscriber> Layer<S> for RingLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut f = Fields::default();
        event.record(&mut f);
        let meta = event.metadata();
        self.0.push(LogRecord {
            seq: 0,
            ts: chrono::Utc::now().timestamp_millis(),
            level: meta.level().as_str(),
            target: meta.target().to_owned(),
            message: f.message,
            fields: f.map,
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::*;

    #[test]
    fn records_filters_and_drops_the_oldest() {
        let ring = LogRing::new(3);
        let sub = tracing_subscriber::registry().with(ring.layer());
        tracing::subscriber::with_default(sub, || {
            tracing::info!(match_id = "aa11", "room started");
            tracing::warn!(match_id = "bb22", slot = 3_u64, "client desync");
            tracing::info!("one");
            tracing::info!("two");
        });
        let (all, next) = ring.query(0, None, 100);
        assert_eq!(next, 4);
        assert_eq!(
            all.iter().map(|r| r.message.as_str()).collect::<Vec<_>>(),
            ["client desync", "one", "two"],
            "capacity 3 keeps the newest"
        );
        assert_eq!(all[0].level, "WARN");
        assert_eq!(all[0].fields["slot"], 3);
        let (hit, _) = ring.query(0, Some("bb22"), 100);
        assert_eq!(hit.len(), 1);
        let (after, _) = ring.query(3, None, 100);
        assert_eq!(after.len(), 1);
        assert_eq!(
            ring.query_json(0, None, 1)["logs"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
