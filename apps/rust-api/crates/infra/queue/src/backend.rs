//! The driver seam and the logic every driver shares: dispatch, retries, dead letters and
//! schedule ticks.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::watch;

use crate::job::{Envelope, HandlerOptions, JobError};
use crate::registry::{JobRegistry, ScheduleEntry};
use crate::{BoxFuture, QueueError, QueueStats, WorkerConfig};

/// How an enqueue dedupes on its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dedupe {
    /// Always store (a fresh id, or a retry of a job that still holds its id).
    None,
    /// No-op while a job with the id waits, is delayed, retries or runs.
    WhileActive,
    /// No-op when the id was ever stored (schedule ticks).
    Ever,
}

/// One storage driver. apalis types stay behind this seam.
pub(crate) trait Backend: Send + Sync + 'static {
    fn name(&self) -> &'static str;

    /// Stores `env` to run at `run_at` (now when `None`); returns `env.id`.
    fn push(
        &self,
        env: Envelope,
        run_at: Option<DateTime<Utc>>,
        dedupe: Dedupe,
    ) -> BoxFuture<'_, Result<String, QueueError>>;

    /// Removes waiting jobs with this id.
    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), QueueError>>;

    /// Claims a schedule tick for this process; false = another process has it.
    fn claim_tick<'a>(
        &'a self,
        schedule_id: &'a str,
        tick: i64,
    ) -> BoxFuture<'a, Result<bool, QueueError>>;

    /// Called before a run; false = the job was cancelled, skip it.
    fn begin<'a>(&'a self, env: &'a Envelope) -> BoxFuture<'a, Result<bool, QueueError>>;

    /// Called when a job is finished for good (done, dead, cancelled): frees its dedupe id.
    fn release<'a>(&'a self, env: &'a Envelope) -> BoxFuture<'a, Result<(), QueueError>>;

    /// A background task the driver needs beside the workers (the Redis cleanup of finished
    /// jobs); it runs until `stop` turns true. `None` when the driver has none.
    fn maintenance(&self, _stop: watch::Receiver<bool>) -> Option<BoxFuture<'static, ()>> {
        None
    }

    /// Sizes of the driver's storage for the admin console; `None` when it has nothing to show.
    fn stats(&self) -> BoxFuture<'_, Result<Option<QueueStats>, QueueError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    /// Builds the consumer loop: pulls jobs into `dispatcher` with `cfg.concurrency` until `stop`
    /// turns true, then waits for running ones within `cfg.shutdown_timeout`.
    fn run(
        &self,
        dispatcher: Arc<Dispatcher>,
        cfg: WorkerConfig,
        stop: watch::Receiver<bool>,
    ) -> Result<BoxFuture<'static, Result<(), QueueError>>, QueueError>;
}

/// Runs one delivered job through its handler and applies the outcome.
pub(crate) struct Dispatcher {
    registry: JobRegistry,
    backend: Arc<dyn Backend>,
}

/// Retry budget of a job whose name this process does not handle: a worker ahead of this one may
/// handle it later.
const UNKNOWN_MAX_ATTEMPTS: u32 = 25;

impl Dispatcher {
    pub fn new(registry: JobRegistry, backend: Arc<dyn Backend>) -> Self {
        Self { registry, backend }
    }

    /// Never fails: every outcome is applied and logged here, so the driver always acks.
    pub async fn dispatch(&self, env: Envelope) {
        match self.backend.begin(&env).await {
            Ok(true) => {}
            Ok(false) => {
                tracing::debug!(job = %env.name, id = %env.id, "queue: cancelled job skipped");
                self.release(&env).await;
                return;
            }
            Err(e) => {
                tracing::warn!(job = %env.name, id = %env.id, error = %e, "queue: begin failed; running anyway")
            }
        }

        let (outcome, opts) = match self.registry.get(&env.name) {
            Some(reg) => {
                let opts = reg.opts;
                let fut = (reg.handler)(env.job());
                // A spawned task turns a panic into an error instead of killing the worker.
                let run = tokio::spawn(tokio::time::timeout(opts.timeout, fut));
                let outcome = match run.await {
                    Ok(Ok(res)) => res,
                    Ok(Err(_)) => Err(JobError::retry(format!(
                        "timed out after {:?}",
                        opts.timeout
                    ))),
                    Err(e) => Err(JobError::retry(format!("handler panicked: {e}"))),
                };
                (outcome, opts)
            }
            None => (
                Err(JobError::retry("no handler registered in this process")),
                HandlerOptions::default().attempts(UNKNOWN_MAX_ATTEMPTS),
            ),
        };

        let max = env.max_attempts.unwrap_or(opts.max_attempts).max(1);
        match outcome {
            Ok(()) => self.release(&env).await,
            Err(err) if err.is_permanent() || env.attempt >= max => {
                tracing::error!(
                    job = %env.name, id = %env.id, attempt = env.attempt, max_attempts = max,
                    error = %err, "queue: job dead"
                );
                self.release(&env).await;
            }
            Err(err) => {
                let delay = opts.retry_delay(env.attempt);
                tracing::warn!(
                    job = %env.name, id = %env.id, attempt = env.attempt, max_attempts = max,
                    retry_in = ?delay, error = %err, "queue: job failed; retrying"
                );
                let mut next = env.clone();
                next.attempt += 1;
                let run_at = Utc::now() + chrono::Duration::from_std(delay).unwrap_or_default();
                if let Err(e) = self.backend.push(next, Some(run_at), Dedupe::None).await {
                    tracing::error!(job = %env.name, id = %env.id, error = %e, "queue: retry enqueue failed; job dead");
                    self.release(&env).await;
                }
            }
        }
    }

    async fn release(&self, env: &Envelope) {
        if let Err(e) = self.backend.release(env).await {
            tracing::warn!(job = %env.name, id = %env.id, error = %e, "queue: release failed");
        }
    }
}

/// Fires one schedule on its UTC ticks until `stop`: each tick is claimed through the driver and
/// enqueued under the id `schedule:<id>:<tick unix>`, so it runs once across processes.
pub(crate) async fn run_schedule(
    entry: ScheduleEntry,
    backend: Arc<dyn Backend>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        let Some(next) = entry.cron.upcoming(Utc).next() else {
            tracing::warn!(schedule = %entry.id, spec = %entry.spec, "queue: schedule has no next tick");
            return;
        };
        let wait = (next - Utc::now()).to_std().unwrap_or(Duration::ZERO);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = stop.wait_for(|s| *s) => return,
        }
        let tick = next.timestamp();
        match backend.claim_tick(&entry.id, tick).await {
            Ok(true) => {
                let env = Envelope {
                    id: format!("schedule:{}:{tick}", entry.id),
                    name: entry.job.clone(),
                    payload: entry.payload.clone(),
                    attempt: 1,
                    max_attempts: None,
                    deduped: true,
                    enqueued_at: Utc::now(),
                };
                if let Err(e) = backend.push(env, None, Dedupe::Ever).await {
                    tracing::error!(schedule = %entry.id, tick, error = %e, "queue: schedule enqueue failed");
                }
            }
            Ok(false) => {}
            Err(e) => {
                tracing::error!(schedule = %entry.id, tick, error = %e, "queue: schedule tick claim failed")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::sync::Mutex;

    use super::*;
    use crate::job::JobError;

    type Pushed = (Envelope, Option<DateTime<Utc>>, Dedupe);

    /// Records what the dispatcher does; never delivers.
    #[derive(Default)]
    struct Fake {
        pushed: Mutex<Vec<Pushed>>,
        released: Mutex<Vec<String>>,
        cancelled: Mutex<Vec<String>>,
        skip: bool,
    }

    impl Backend for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn push(
            &self,
            env: Envelope,
            run_at: Option<DateTime<Utc>>,
            dedupe: Dedupe,
        ) -> BoxFuture<'_, Result<String, QueueError>> {
            let id = env.id.clone();
            self.pushed.lock().unwrap().push((env, run_at, dedupe));
            Box::pin(std::future::ready(Ok(id)))
        }
        fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
            self.cancelled.lock().unwrap().push(id.to_owned());
            Box::pin(std::future::ready(Ok(())))
        }
        fn claim_tick<'a>(&'a self, _: &'a str, _: i64) -> BoxFuture<'a, Result<bool, QueueError>> {
            Box::pin(std::future::ready(Ok(true)))
        }
        fn begin<'a>(&'a self, _: &'a Envelope) -> BoxFuture<'a, Result<bool, QueueError>> {
            Box::pin(std::future::ready(Ok(!self.skip)))
        }
        fn release<'a>(&'a self, env: &'a Envelope) -> BoxFuture<'a, Result<(), QueueError>> {
            self.released.lock().unwrap().push(env.id.clone());
            Box::pin(std::future::ready(Ok(())))
        }
        fn run(
            &self,
            _: Arc<Dispatcher>,
            _: WorkerConfig,
            _: watch::Receiver<bool>,
        ) -> Result<BoxFuture<'static, Result<(), QueueError>>, QueueError> {
            Err(QueueError::Closed)
        }
    }

    fn env(id: &str, name: &str, attempt: u32) -> Envelope {
        Envelope {
            id: id.into(),
            name: name.into(),
            payload: serde_json::Value::Null,
            attempt,
            max_attempts: None,
            deduped: false,
            enqueued_at: Utc::now(),
        }
    }

    fn registry(opts: HandlerOptions) -> JobRegistry {
        let mut r = JobRegistry::new();
        r.register_with("t.ok", opts, |_| async { Ok(()) }).unwrap();
        r.register_with("t.retry", opts, |_| async { Err(JobError::retry("later")) })
            .unwrap();
        r.register_with("t.perm", opts, |_| async {
            Err(JobError::permanent("never"))
        })
        .unwrap();
        r.register_with(
            "t.slow",
            opts.timeout(Duration::from_millis(50)),
            |_| async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(())
            },
        )
        .unwrap();
        r.register_with("t.panic", opts, |_| async {
            panic!("boom");
        })
        .unwrap();
        r
    }

    fn setup(skip: bool) -> (Arc<Fake>, Dispatcher) {
        let fake = Arc::new(Fake {
            skip,
            ..Fake::default()
        });
        let opts = HandlerOptions::default()
            .attempts(3)
            .backoff(Duration::from_secs(10));
        let d = Dispatcher::new(registry(opts), fake.clone());
        (fake, d)
    }

    fn pushed(f: &Fake) -> Vec<Pushed> {
        f.pushed.lock().unwrap().clone()
    }
    fn released(f: &Fake) -> Vec<String> {
        f.released.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn dispatch_applies_outcomes() {
        let (f, d) = setup(false);

        // success releases and re-enqueues nothing
        d.dispatch(env("ok", "t.ok", 1)).await;
        assert_eq!(released(&f), ["ok"]);
        assert!(pushed(&f).is_empty());

        // a retryable failure pushes attempt + 1 at now + backoff, keeps the id, never releases
        let before = Utc::now();
        d.dispatch(env("r1", "t.retry", 1)).await;
        let p = pushed(&f);
        assert_eq!(p.len(), 1);
        let (next, run_at, dedupe) = &p[0];
        assert_eq!((next.id.as_str(), next.attempt), ("r1", 2));
        assert_eq!(*dedupe, Dedupe::None);
        let wait = (run_at.unwrap() - before).num_milliseconds();
        assert!(
            (9_900..=11_000).contains(&wait),
            "first retry waits ~10s, got {wait}ms"
        );
        assert_eq!(released(&f), ["ok"]);

        // the delay doubles with the attempt
        d.dispatch(env("r2", "t.retry", 2)).await;
        let wait = (pushed(&f)[1].1.unwrap() - Utc::now()).num_milliseconds();
        assert!(
            (19_000..=20_100).contains(&wait),
            "second retry waits ~20s, got {wait}ms"
        );

        // the last attempt is dead: released, not pushed
        d.dispatch(env("r3", "t.retry", 3)).await;
        assert_eq!(pushed(&f).len(), 2);
        assert_eq!(released(&f), ["ok", "r3"]);

        // a permanent failure is dead on the first attempt
        d.dispatch(env("p1", "t.perm", 1)).await;
        assert_eq!(pushed(&f).len(), 2);
        assert_eq!(released(&f), ["ok", "r3", "p1"]);

        // the enqueue's max_attempts beats the registration's
        let mut one = env("m1", "t.retry", 1);
        one.max_attempts = Some(1);
        d.dispatch(one).await;
        assert_eq!(pushed(&f).len(), 2);
        assert_eq!(released(&f).last().unwrap(), "m1");
        let mut five = env("m5", "t.retry", 3);
        five.max_attempts = Some(5);
        d.dispatch(five).await;
        assert_eq!(pushed(&f).len(), 3, "attempt 3 of 5 retries");
        assert_eq!(pushed(&f)[2].0.attempt, 4);

        // a name this process does not handle retries up to 25 attempts, then dies
        d.dispatch(env("u1", "t.unknown", 1)).await;
        assert_eq!(pushed(&f).len(), 4);
        d.dispatch(env("u24", "t.unknown", 24)).await;
        assert_eq!(pushed(&f).len(), 5);
        d.dispatch(env("u25", "t.unknown", 25)).await;
        assert_eq!(pushed(&f).len(), 5);
        assert_eq!(released(&f).last().unwrap(), "u25");
    }

    #[tokio::test]
    async fn cancelled_job_is_skipped_and_released() {
        let (f, d) = setup(true);
        d.dispatch(env("c", "t.perm", 1)).await;
        assert_eq!(released(&f), ["c"]);
        assert!(pushed(&f).is_empty());
    }

    #[tokio::test]
    async fn dispatch_timeout_and_panic_retry() {
        let (f, d) = setup(false);
        let started = std::time::Instant::now();
        d.dispatch(env("slow", "t.slow", 1)).await;
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the timeout cut the handler"
        );
        d.dispatch(env("pan", "t.panic", 1)).await;
        let p = pushed(&f);
        assert_eq!(p.len(), 2, "a timeout and a panic both retry");
        assert_eq!(p[0].0.id, "slow");
        assert_eq!(p[1].0.id, "pan");
        assert!(p.iter().all(|(e, _, _)| e.attempt == 2));
        assert!(released(&f).is_empty());
        // and are dead on the last attempt
        d.dispatch(env("pan", "t.panic", 3)).await;
        assert_eq!(released(&f), ["pan"]);
    }

    #[tokio::test]
    async fn schedule_ticks_enqueue_once_with_a_tick_id() {
        use std::str::FromStr;
        let fake = Arc::new(Fake::default());
        let entry = ScheduleEntry {
            id: "every".into(),
            spec: "* * * * * *".into(),
            cron: apalis_cron::Schedule::from_str("* * * * * *").unwrap(),
            job: "t.ok".into(),
            payload: serde_json::json!({ "a": 1 }),
        };
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(run_schedule(entry, fake.clone(), stop_rx));
        tokio::time::sleep(Duration::from_millis(2600)).await;
        stop_tx.send(true).unwrap();
        task.await.unwrap();
        let p = pushed(&fake);
        assert!(p.len() >= 2, "{} ticks", p.len());
        let mut ids: Vec<_> = p.iter().map(|(e, _, _)| e.id.clone()).collect();
        assert!(ids.iter().all(|i| i.starts_with("schedule:every:")));
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), p.len(), "one enqueue per tick");
        assert!(
            p.iter()
                .all(|(e, _, d)| *d == Dedupe::Ever && e.deduped && e.name == "t.ok")
        );
        assert_eq!(p[0].0.payload, serde_json::json!({ "a": 1 }));
    }
}
