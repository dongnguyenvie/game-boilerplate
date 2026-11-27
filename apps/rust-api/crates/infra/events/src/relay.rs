//! [`Relay`]: drains an [`Outbox`] into the queue in the worker role.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::{BATCH_SIZE, Outbox, RELAY_INTERVAL};

/// The relay of one outbox: every interval, and at once when a publish of this process commits;
/// a full batch is followed by the next at once. Any number of processes may run one: rows are
/// claimed with `FOR UPDATE SKIP LOCKED`.
pub struct Relay {
    outbox: Arc<dyn Outbox>,
    interval: Duration,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay")
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

impl Relay {
    /// A stopped relay of `outbox`; a zero `interval` is [`RELAY_INTERVAL`].
    pub fn new(outbox: Arc<dyn Outbox>, interval: Duration) -> Self {
        let interval = if interval.is_zero() {
            RELAY_INTERVAL
        } else {
            interval
        };
        Self { outbox, interval }
    }

    /// Runs the relay on a tokio task until [`RelayHandle::shutdown`]. Start it after the queue
    /// workers (`rb_app`).
    pub fn start(self) -> RelayHandle {
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(run(self.outbox, self.interval, stop_rx));
        RelayHandle { stop, task }
    }
}

/// The running relay of [`Relay::start`].
#[derive(Debug)]
pub struct RelayHandle {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl RelayHandle {
    /// Stops the relay: the batch in flight finishes within `budget`, past it the task is aborted
    /// and the batch rolls back (its events are relayed on the next start). Runs after the queue
    /// drained; a batch that meets the closed queue rolls back the same way, quietly.
    pub async fn shutdown(self, budget: Duration) {
        let _ = self.stop.send(true);
        let abort = self.task.abort_handle();
        if tokio::time::timeout(budget, self.task).await.is_err() {
            tracing::warn!("events: relay shutdown budget spent; cancelling the batch in flight");
            abort.abort();
        }
    }
}

async fn run(outbox: Arc<dyn Outbox>, interval: Duration, mut stop: watch::Receiver<bool>) {
    loop {
        drain(&*outbox, &stop).await;
        if *stop.borrow() {
            return;
        }
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    return;
                }
            }
            () = tokio::time::sleep(interval) => {}
            () = outbox.woken().notified() => {}
        }
    }
}

/// Relays batches while they come back full.
async fn drain(outbox: &dyn Outbox, stop: &watch::Receiver<bool>) {
    while !*stop.borrow() {
        match outbox.relay_once().await {
            Err(e) => {
                if !e.is_closed() {
                    tracing::error!(component = "events", error = %e, "events: relay failed");
                }
                return;
            }
            Ok(n) if n < BATCH_SIZE => return,
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::sync::atomic::{AtomicUsize, Ordering};

    use chrono::{DateTime, Utc};
    use rb_infra_queue::{BoxFuture, Queue};
    use tokio::sync::Notify;

    use super::*;
    use crate::testutil::{Mode, RecQueue};
    use crate::{EventsError, MemoryOutbox, Publisher, Router};

    async fn until(what: &str, mut cond: impl FnMut() -> bool) {
        for _ in 0..400 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    fn outbox(q: &Arc<RecQueue>) -> Arc<MemoryOutbox> {
        let out = Arc::new(MemoryOutbox::new(Some(q.clone() as Arc<dyn Queue>)));
        out.route("safety", "a.b");
        out
    }

    #[tokio::test]
    async fn relay_drains_on_tick_and_wake() {
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = outbox(&q);
        // an event waiting before the relay starts is drained at once, though the tick is far off
        out.record("a.b", serde_json::json!(1)).unwrap();
        let relay = Relay::new(out.clone() as Arc<dyn Outbox>, Duration::from_secs(30)).start();
        until("the start drain", || q.names().len() == 1).await;
        // a publish of this process wakes it long before the next tick
        out.record("a.b", serde_json::json!(2)).unwrap();
        until("the wake", || q.names().len() == 2).await;
        relay.shutdown(Duration::from_secs(2)).await;
        // each event once
        assert_eq!(q.ids().len(), 2);
        assert_ne!(q.ids()[0], q.ids()[1]);

        // a zero interval means the default
        assert_eq!(
            Relay::new(out as Arc<dyn Outbox>, Duration::ZERO).interval,
            crate::RELAY_INTERVAL
        );
    }

    /// An outbox that only counts and fails: the loop's shape without a driver.
    struct Counting {
        calls: AtomicUsize,
        closed: bool,
        wake: Notify,
    }

    impl Publisher for Counting {
        fn publish<'a, 'c>(
            &'a self,
            _: &'a mut rb_kernel_db::Tx<'c>,
            _: &'a str,
            _: serde_json::Value,
        ) -> BoxFuture<'a, Result<(), EventsError>> {
            Box::pin(std::future::ready(Ok(())))
        }
    }
    impl Router for Counting {
        fn route(&self, _: &str, _: &str) {}
    }
    impl Outbox for Counting {
        fn relay_once(&self) -> BoxFuture<'_, Result<usize, EventsError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let err = if self.closed {
                EventsError::Queue(rb_infra_queue::QueueError::Closed)
            } else {
                EventsError::Enqueue("down".into())
            };
            Box::pin(std::future::ready(Err(err)))
        }
        fn sweep(&self, _: DateTime<Utc>, _: i64) -> BoxFuture<'_, Result<u64, EventsError>> {
            Box::pin(std::future::ready(Ok(0)))
        }
        fn woken(&self) -> &Notify {
            &self.wake
        }
    }

    #[tokio::test]
    async fn relay_follows_full_batch() {
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = outbox(&q);
        let total = BATCH_SIZE + BATCH_SIZE / 2;
        for i in 0..total {
            out.record("a.b", serde_json::json!(i)).unwrap();
        }
        // the interval is far off: the second (partial) batch follows the full one at once
        let relay = Relay::new(out.clone() as Arc<dyn Outbox>, Duration::from_secs(60)).start();
        until("both batches", || q.names().len() == total).await;
        relay.shutdown(Duration::from_secs(2)).await;
        assert_eq!(q.ids().len(), total);
        // and a batch below the size ends the drain: nothing left to relay
        assert_eq!(out.relay_once().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn relay_shutdown_quiet_on_closed_queue() {
        // A closed queue ends the drain without a retry loop: one call, then the interval.
        for closed in [true, false] {
            let c = Arc::new(Counting {
                calls: AtomicUsize::new(0),
                closed,
                wake: Notify::new(),
            });
            let relay = Relay::new(c.clone() as Arc<dyn Outbox>, Duration::from_secs(60)).start();
            tokio::time::sleep(Duration::from_millis(250)).await;
            assert_eq!(
                c.calls.load(Ordering::SeqCst),
                1,
                "closed={closed}: no hot loop on an error"
            );
            // a wake runs it again
            c.wake.notify_one();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(c.calls.load(Ordering::SeqCst), 2);
            let t0 = std::time::Instant::now();
            relay.shutdown(Duration::from_secs(2)).await;
            assert!(
                t0.elapsed() < Duration::from_secs(1),
                "shutdown stops the loop promptly"
            );
        }

        // events a closed queue refused stay for the next start
        let q = Arc::new(RecQueue::new(Mode::Closed));
        let out = outbox(&q);
        out.record("a.b", serde_json::json!(1)).unwrap();
        let relay = Relay::new(out.clone() as Arc<dyn Outbox>, Duration::from_secs(60)).start();
        tokio::time::sleep(Duration::from_millis(200)).await;
        relay.shutdown(Duration::from_secs(2)).await;
        assert!(q.names().is_empty());
        q.set(Mode::Ok);
        let relay = Relay::new(out as Arc<dyn Outbox>, Duration::from_secs(60)).start();
        until("the retry after restart", || q.names().len() == 1).await;
        relay.shutdown(Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn shutdown_aborts_a_stuck_batch_past_the_budget() {
        let q = Arc::new(RecQueue::new(Mode::Ok).slow(Duration::from_secs(30)));
        let out = outbox(&q);
        out.record("a.b", serde_json::json!(1)).unwrap();
        let relay = Relay::new(out as Arc<dyn Outbox>, Duration::from_secs(60)).start();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let t0 = std::time::Instant::now();
        relay.shutdown(Duration::from_millis(300)).await;
        assert!(t0.elapsed() < Duration::from_secs(3));
    }
}
