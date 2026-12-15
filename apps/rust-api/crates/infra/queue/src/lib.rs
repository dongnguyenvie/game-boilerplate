//! `rb_infra_queue`: background jobs on apalis 0.7 behind our own types.
//!
//! Modules see [`Queue`] (enqueue, cancel), [`JobRegistry`] (handlers and schedules), [`Job`],
//! [`JobError`], [`HandlerOptions`] and [`EnqueueOptions`]; no apalis type is public, so a
//! library swap touches this crate only.
//!
//! - Jobs are named `<lane>.<job-kebab>` and carry a JSON payload.
//! - An enqueue takes a delay, a dedupe id and max attempts.
//! - A handler answers `Ok`, [`JobError::Retry`] (exponential backoff until the attempts are
//!   spent) or [`JobError::Permanent`] (no retry); the last failure is logged at ERROR.
//! - Schedules are 5-field cron specs in UTC that fire once per tick across processes.
//! - [`QueueService::start`] runs the workers (concurrency from [`WorkerConfig`]) and the
//!   schedules; [`Workers::shutdown`] stops taking jobs and waits for running ones within the
//!   budget.
//!
//! Drivers (`QUEUE_DRIVER`): `postgres` (apalis-sql, feature `postgres`), `redis` (apalis-redis,
//! feature `redis`) and `memory` (in-process, for tests and single-process dev).
//!
//! Retries, dead letters, dedupe and tick claims are done by this wrapper the same way on every
//! driver: apalis delivers and stores, the wrapper decides. A failed attempt re-enqueues the job
//! (same id, attempt + 1) at its backoff and acknowledges the apalis task; apalis never retries.
//!
//! # Example
//!
//! ```no_run
//! use std::time::Duration;
//! use rb_infra_queue::{
//!     EnqueueOptions, HandlerOptions, JobError, JobRegistry, Queue, QueueExt, QueueService,
//!     WorkerConfig,
//! };
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct SendDigest {
//!     member_id: String,
//! }
//!
//! # async fn demo() -> Result<(), rb_infra_queue::QueueError> {
//! let queue = QueueService::memory();
//!
//! // A module's `jobs(&mut JobRegistry)`.
//! let mut registry = JobRegistry::new();
//! registry.register_typed(
//!     "notifications.send-digest",
//!     HandlerOptions::default().attempts(5).backoff(Duration::from_secs(10)),
//!     |payload: SendDigest, _job| async move {
//!         if payload.member_id.is_empty() {
//!             return Err(JobError::permanent("no member"));
//!         }
//!         Ok(())
//!     },
//! )?;
//! registry.schedule(
//!     "notifications.daily-digest",
//!     "0 8 * * *",
//!     "notifications.send-digest",
//!     &SendDigest { member_id: "all".into() },
//! )?;
//!
//! // The worker role (`rb_app`).
//! let workers = queue.start(registry, WorkerConfig::default())?;
//!
//! // A use case: a second enqueue with the same dedupe id while the first waits is a no-op.
//! let id = queue
//!     .enqueue_json(
//!         "notifications.send-digest",
//!         &SendDigest { member_id: "m1".into() },
//!         EnqueueOptions::new()
//!             .dedupe_id("notifications:send-digest:m1")
//!             .delay(Duration::from_secs(60)),
//!     )
//!     .await?;
//! queue.cancel(&id).await?;
//!
//! workers.shutdown().await;
//! # Ok(())
//! # }
//! ```

mod backend;
mod drivers;
mod job;
mod registry;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde::Serialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use backend::{Backend, Dedupe, Dispatcher};
pub use job::{
    EnqueueOptions, HandlerOptions, Job, JobError, JobResult, MAX_BACKOFF, validate_name,
};
pub use registry::JobRegistry;

#[cfg(feature = "postgres")]
pub use drivers::postgres::PostgresOptions;
#[cfg(feature = "redis")]
pub use drivers::redis::{CleanupOptions, RedisOptions};

/// A boxed `Send` future: the object-safe async of the component traits.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One run of the Redis cleanup of finished jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct CleanupRun {
    pub at: chrono::DateTime<Utc>,
    pub done_removed: u64,
    pub dead_removed: u64,
    pub took_ms: u64,
}

/// What the storage of a driver holds, for an admin console or a check. Only the Redis driver
/// reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueStats {
    pub driver: &'static str,
    /// Entries of the done set (finished jobs waiting for the cleanup).
    pub done_jobs: u64,
    /// Entries of the dead set.
    pub dead_jobs: u64,
    /// Fields of the job data hash (payloads of every job still stored).
    pub job_data: u64,
    /// Fields of the `::result` hash.
    pub job_results: u64,
    pub last_cleanup: Option<CleanupRun>,
}

/// Errors of the queue component; converted into `AppError` at the `app` boundary.
#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("queue: invalid job name {0:?} (want <lane>.<job-kebab>)")]
    InvalidName(String),
    #[error("queue: a handler is already registered for {0}")]
    DuplicateHandler(String),
    #[error("queue: no handler registered for {0}")]
    MissingHandler(String),
    #[error("queue: schedule {id}: {reason}")]
    InvalidSchedule { id: String, reason: String },
    #[error("queue: payload: {0}")]
    Payload(String),
    #[error("queue: workers already started")]
    AlreadyStarted,
    #[error("queue: closed")]
    Closed,
    #[error("queue: backend: {0}")]
    Backend(String),
}

/// What modules receive in `Deps` (as `Arc<dyn Queue>`): enqueue and cancel.
pub trait Queue: Send + Sync {
    /// Enqueues `name` with `payload`; returns the job id (the dedupe id when one is given).
    fn enqueue<'a>(
        &'a self,
        name: &'a str,
        payload: serde_json::Value,
        opts: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>>;

    /// Removes a waiting or delayed job by id; a running or unknown job is left alone.
    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), QueueError>>;

    /// Sizes of the driver's storage and the last cleanup run; `None` unless the driver is redis.
    fn stats(&self) -> BoxFuture<'_, Result<Option<QueueStats>, QueueError>> {
        Box::pin(std::future::ready(Ok(None)))
    }
}

/// Typed helpers over any [`Queue`].
pub trait QueueExt: Queue {
    /// Serializes `payload` and enqueues it.
    fn enqueue_json<'a, P: Serialize + ?Sized>(
        &'a self,
        name: &'a str,
        payload: &P,
        opts: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>> {
        match serde_json::to_value(payload) {
            Ok(v) => self.enqueue(name, v, opts),
            Err(e) => Box::pin(std::future::ready(Err(QueueError::Payload(e.to_string())))),
        }
    }
}

impl<Q: Queue + ?Sized> QueueExt for Q {}

/// The driver chosen by `QUEUE_DRIVER`; `rb_app` builds it from config.
#[derive(Debug, Clone)]
pub enum QueueDriver {
    Memory,
    #[cfg(feature = "postgres")]
    Postgres(PostgresOptions),
    #[cfg(feature = "redis")]
    Redis(RedisOptions),
}

/// Worker settings of one process.
#[derive(Debug, Clone, Copy)]
pub struct WorkerConfig {
    /// Jobs this process runs at once (default 4).
    pub concurrency: usize,
    /// How long [`Workers::shutdown`] waits for running jobs before it cancels them
    /// (`SHUTDOWN_TIMEOUT_MS`).
    pub shutdown_timeout: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            concurrency: 4,
            shutdown_timeout: Duration::from_secs(15),
        }
    }
}

/// The queue component: a [`Queue`] plus the worker role.
#[derive(Clone)]
pub struct QueueService {
    backend: Arc<dyn Backend>,
}

impl std::fmt::Debug for QueueService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueueService")
            .field("driver", &self.backend.name())
            .finish()
    }
}

impl QueueService {
    /// In-process driver: jobs live in memory and are lost with the process.
    pub fn memory() -> Self {
        Self {
            backend: Arc::new(drivers::memory::MemoryBackend::new()),
        }
    }

    /// Connects the driver. Postgres expects the apalis tables to exist (created by a SQL
    /// migration); redis needs `REDIS_URL`.
    pub async fn connect(driver: QueueDriver) -> Result<Self, QueueError> {
        let backend: Arc<dyn Backend> = match driver {
            QueueDriver::Memory => Arc::new(drivers::memory::MemoryBackend::new()),
            #[cfg(feature = "postgres")]
            QueueDriver::Postgres(o) => {
                Arc::new(drivers::postgres::PostgresBackend::connect(o).await?)
            }
            #[cfg(feature = "redis")]
            QueueDriver::Redis(o) => Arc::new(drivers::redis::RedisBackend::connect(o).await?),
        };
        Ok(Self { backend })
    }

    /// Runs the handlers and schedules of `registry` in this process (the worker role).
    /// Fails when a declared name or a schedule has no handler (and, on the memory driver, when
    /// already started).
    pub fn start(&self, registry: JobRegistry, cfg: WorkerConfig) -> Result<Workers, QueueError> {
        registry.check()?;
        let (stop_tx, stop_rx) = watch::channel(false);
        let schedules = registry.schedules.clone();
        let dispatcher = Arc::new(Dispatcher::new(registry, Arc::clone(&self.backend)));
        let mut tasks = Vec::with_capacity(schedules.len() + 1);
        let run = self
            .backend
            .run(Arc::clone(&dispatcher), cfg, stop_rx.clone())?;
        tasks.push(tokio::spawn(async move {
            if let Err(e) = run.await {
                tracing::error!(error = %e, "queue: workers stopped with an error");
            }
        }));
        if let Some(maintenance) = self.backend.maintenance(stop_rx.clone()) {
            tasks.push(tokio::spawn(maintenance));
        }
        for entry in schedules {
            tasks.push(tokio::spawn(backend::run_schedule(
                entry,
                Arc::clone(&self.backend),
                stop_rx.clone(),
            )));
        }
        Ok(Workers {
            stop: stop_tx,
            tasks,
            budget: cfg.shutdown_timeout,
        })
    }
}

impl Queue for QueueService {
    fn enqueue<'a>(
        &'a self,
        name: &'a str,
        payload: serde_json::Value,
        opts: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>> {
        Box::pin(async move {
            validate_name(name)?;
            let (id, deduped) = match opts.dedupe_id {
                Some(id) if !id.is_empty() => (id, true),
                _ => (uuid::Uuid::now_v7().to_string(), false),
            };
            let env = job::Envelope {
                id,
                name: name.to_owned(),
                payload,
                attempt: 1,
                max_attempts: opts.max_attempts,
                deduped,
                enqueued_at: Utc::now(),
            };
            let run_at = opts
                .delay
                .and_then(|d| chrono::Duration::from_std(d).ok())
                .map(|d| Utc::now() + d);
            let dedupe = if deduped {
                Dedupe::WhileActive
            } else {
                Dedupe::None
            };
            self.backend.push(env, run_at, dedupe).await
        })
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        self.backend.cancel(id)
    }

    fn stats(&self) -> BoxFuture<'_, Result<Option<QueueStats>, QueueError>> {
        self.backend.stats()
    }
}

/// The running workers and schedules of [`QueueService::start`].
#[derive(Debug)]
pub struct Workers {
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
    budget: Duration,
}

impl Workers {
    /// Stops the schedules and the intake, lets running jobs finish within the shutdown budget,
    /// then cancels what is left. Waiting and delayed jobs stay in Postgres / Redis for the next
    /// worker; the memory driver drops them.
    pub async fn shutdown(self) {
        let _ = self.stop.send(true);
        let aborts: Vec<_> = self.tasks.iter().map(JoinHandle::abort_handle).collect();
        // The drivers honour the budget themselves; the margin covers their last acks.
        let all = async {
            for t in self.tasks {
                let _ = t.await;
            }
        };
        if tokio::time::timeout(self.budget + Duration::from_secs(1), all)
            .await
            .is_err()
        {
            tracing::warn!("queue: shutdown budget spent; cancelling running jobs");
            aborts.iter().for_each(tokio::task::AbortHandle::abort);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    //! The driver suite: every case runs on memory, and on Redis and Postgres when `REDIS_URL` /
    //! `DATABASE_URL` are set (the Postgres schema comes from the SQL migrations, apalis
    //! included). Postgres jobs share one namespace, so those tests run one at a time on a
    //! cleaned table; Redis tests get a key prefix of their own.

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Instant;

    use tokio::sync::Notify;

    use super::*;

    static PG_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    const POLL: Duration = Duration::from_millis(100);

    /// A queue on the named driver, or `None` when the environment lacks it. The guard keeps the
    /// shared Postgres table to one test.
    struct Rig {
        driver: &'static str,
        redis_prefix: String,
        _guard: Option<tokio::sync::MutexGuard<'static, ()>>,
    }

    impl Rig {
        async fn new(driver: &'static str) -> Option<Self> {
            let mut rig = Self {
                driver,
                redis_prefix: format!("rbtest:{}:", uuid::Uuid::now_v7()),
                _guard: None,
            };
            match driver {
                "memory" => {}
                "redis" => {
                    std::env::var("REDIS_URL").ok()?;
                }
                "postgres" => {
                    let url = std::env::var("DATABASE_URL").ok()?;
                    rig._guard = Some(PG_LOCK.lock().await);
                    let pool = sqlx::PgPool::connect(&url).await.expect("connect postgres");
                    sqlx::query("DELETE FROM apalis.jobs WHERE job_type = 'rb.jobs'")
                        .execute(&pool)
                        .await
                        .expect("apalis.jobs exists: run `rb_bin_cli migrate`");
                }
                _ => unreachable!(),
            }
            Some(rig)
        }

        /// A new "process": its own connections to the same storage.
        async fn service(&self) -> QueueService {
            let driver = match self.driver {
                "memory" => QueueDriver::Memory,
                "redis" => {
                    let mut o = RedisOptions::new(
                        std::env::var("REDIS_URL").unwrap(),
                        self.redis_prefix.clone(),
                    );
                    o.poll_interval = POLL;
                    QueueDriver::Redis(o)
                }
                _ => {
                    let mut o = PostgresOptions::new(std::env::var("DATABASE_URL").unwrap());
                    o.poll_interval = POLL;
                    QueueDriver::Postgres(o)
                }
            };
            QueueService::connect(driver).await.expect("connect queue")
        }
    }

    fn cfg(budget: Duration) -> WorkerConfig {
        WorkerConfig {
            concurrency: 4,
            shutdown_timeout: budget,
        }
    }

    async fn until(what: &str, mut cond: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !cond() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn counter() -> Arc<AtomicU32> {
        Arc::new(AtomicU32::new(0))
    }

    fn counting(name: &str, n: &Arc<AtomicU32>) -> JobRegistry {
        let n = Arc::clone(n);
        let mut r = JobRegistry::new();
        r.register(name, move |_| {
            let n = Arc::clone(&n);
            async move {
                n.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })
        .unwrap();
        r
    }

    macro_rules! suite {
        ($($case:ident),+ $(,)?) => {
            mod memory { $(
                #[tokio::test]
                async fn $case() {
                    if let Some(rig) = super::Rig::new("memory").await { super::$case(rig).await }
                }
            )+ }
            mod redis { $(
                #[tokio::test]
                async fn $case() {
                    if let Some(rig) = super::Rig::new("redis").await { super::$case(rig).await }
                }
            )+ }
            mod postgres { $(
                #[tokio::test]
                async fn $case() {
                    if let Some(rig) = super::Rig::new("postgres").await { super::$case(rig).await }
                }
            )+ }
        };
    }

    suite!(
        enqueue_runs_with_payload,
        enqueue_delay_runs_later,
        enqueue_dedupes_while_active,
        enqueue_replaces_finished,
        retry_until_success,
        permanent_failure_runs_once,
        retries_stop_at_max_attempts,
        cancel_waiting_only,
        shutdown_honours_budget,
        shutdown_waits_for_running_job,
        schedule_tick_fires_once_across_processes,
    );

    async fn enqueue_runs_with_payload(rig: Rig) {
        let svc = rig.service().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut r = JobRegistry::new();
        let s = Arc::clone(&seen);
        r.register("t.payload", move |job| {
            let s = Arc::clone(&s);
            async move {
                s.lock().unwrap().push((job.id, job.attempt, job.payload));
                Ok(())
            }
        })
        .unwrap();
        // jobs enqueued before the workers start are delivered once they do
        let id = svc
            .enqueue_json(
                "t.payload",
                &serde_json::json!({ "n": 7 }),
                EnqueueOptions::new(),
            )
            .await
            .unwrap();
        assert!(!id.is_empty());
        let w = svc.start(r, cfg(Duration::from_secs(2))).unwrap();
        until("the job", || !seen.lock().unwrap().is_empty()).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        w.shutdown().await;
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "delivered exactly once");
        assert_eq!(seen[0], (id, 1, serde_json::json!({ "n": 7 })));
    }

    async fn enqueue_delay_runs_later(rig: Rig) {
        let svc = rig.service().await;
        let n = counter();
        let w = svc
            .start(counting("t.delay", &n), cfg(Duration::from_secs(2)))
            .unwrap();
        let t0 = Instant::now();
        svc.enqueue(
            "t.delay",
            serde_json::Value::Null,
            EnqueueOptions::new().delay(Duration::from_secs(3)),
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert_eq!(n.load(Ordering::SeqCst), 0, "not before its time");
        until("the delayed job", || n.load(Ordering::SeqCst) == 1).await;
        // Redis schedules at whole seconds (floor), so allow a second of slack
        assert!(
            t0.elapsed() >= Duration::from_millis(1900),
            "{:?}",
            t0.elapsed()
        );
        w.shutdown().await;
    }

    async fn enqueue_dedupes_while_active(rig: Rig) {
        let svc = rig.service().await;
        let n = counter();
        let o = || EnqueueOptions::new().dedupe_id("dedupe:one");
        let a = svc
            .enqueue("t.dedupe", serde_json::Value::Null, o())
            .await
            .unwrap();
        let b = svc
            .enqueue("t.dedupe", serde_json::Value::Null, o())
            .await
            .unwrap();
        assert_eq!(a, "dedupe:one");
        assert_eq!(a, b, "the second enqueue returns the same id");
        // without a dedupe id every enqueue is a new job
        let x = svc
            .enqueue("t.dedupe", serde_json::Value::Null, EnqueueOptions::new())
            .await
            .unwrap();
        let y = svc
            .enqueue("t.dedupe", serde_json::Value::Null, EnqueueOptions::new())
            .await
            .unwrap();
        assert_ne!(x, y);
        let w = svc
            .start(counting("t.dedupe", &n), cfg(Duration::from_secs(2)))
            .unwrap();
        until("three runs", || n.load(Ordering::SeqCst) >= 3).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            n.load(Ordering::SeqCst),
            3,
            "the deduped pair ran once, the two plain jobs once each"
        );
        w.shutdown().await;
    }

    async fn enqueue_replaces_finished(rig: Rig) {
        let svc = rig.service().await;
        let n = counter();
        let w = svc
            .start(counting("t.again", &n), cfg(Duration::from_secs(2)))
            .unwrap();
        let o = || EnqueueOptions::new().dedupe_id("again:1");
        svc.enqueue("t.again", serde_json::Value::Null, o())
            .await
            .unwrap();
        until("the first run", || n.load(Ordering::SeqCst) == 1).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        svc.enqueue("t.again", serde_json::Value::Null, o())
            .await
            .unwrap();
        until("the second run", || n.load(Ordering::SeqCst) == 2).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(n.load(Ordering::SeqCst), 2);
        w.shutdown().await;
    }

    async fn retry_until_success(rig: Rig) {
        let svc = rig.service().await;
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let mut r = JobRegistry::new();
        let a = Arc::clone(&attempts);
        r.register_with(
            "t.flaky",
            HandlerOptions::default()
                .attempts(5)
                .backoff(Duration::from_millis(100)),
            move |job| {
                let a = Arc::clone(&a);
                async move {
                    a.lock().unwrap().push(job.attempt);
                    if job.attempt < 3 {
                        Err(JobError::retry("not yet"))
                    } else {
                        Ok(())
                    }
                }
            },
        )
        .unwrap();
        let w = svc.start(r, cfg(Duration::from_secs(2))).unwrap();
        svc.enqueue("t.flaky", serde_json::Value::Null, EnqueueOptions::new())
            .await
            .unwrap();
        until("three attempts", || attempts.lock().unwrap().len() >= 3).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        w.shutdown().await;
        assert_eq!(
            *attempts.lock().unwrap(),
            [1, 2, 3],
            "retried with attempt + 1, then stopped on success"
        );
    }

    async fn permanent_failure_runs_once(rig: Rig) {
        let svc = rig.service().await;
        let n = counter();
        let mut r = JobRegistry::new();
        let c = Arc::clone(&n);
        r.register_with(
            "t.perm",
            HandlerOptions::default()
                .attempts(5)
                .backoff(Duration::from_millis(50)),
            move |_| {
                let c = Arc::clone(&c);
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    Err(JobError::permanent("bad input"))
                }
            },
        )
        .unwrap();
        let w = svc.start(r, cfg(Duration::from_secs(2))).unwrap();
        svc.enqueue("t.perm", serde_json::Value::Null, EnqueueOptions::new())
            .await
            .unwrap();
        until("the run", || n.load(Ordering::SeqCst) >= 1).await;
        tokio::time::sleep(Duration::from_millis(800)).await;
        w.shutdown().await;
        assert_eq!(
            n.load(Ordering::SeqCst),
            1,
            "a permanent failure is never retried"
        );
    }

    async fn retries_stop_at_max_attempts(rig: Rig) {
        let svc = rig.service().await;
        let n = counter();
        let mut r = JobRegistry::new();
        let c = Arc::clone(&n);
        r.register_with(
            "t.always-fails",
            HandlerOptions::default()
                .attempts(10)
                .backoff(Duration::from_millis(50)),
            move |_| {
                let c = Arc::clone(&c);
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    Err(JobError::retry("still failing"))
                }
            },
        )
        .unwrap();
        let w = svc.start(r, cfg(Duration::from_secs(2))).unwrap();
        svc.enqueue(
            "t.always-fails",
            serde_json::Value::Null,
            EnqueueOptions::new().max_attempts(3),
        )
        .await
        .unwrap();
        until("three attempts", || n.load(Ordering::SeqCst) >= 3).await;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        w.shutdown().await;
        assert_eq!(
            n.load(Ordering::SeqCst),
            3,
            "the enqueue's max_attempts is the cap"
        );
    }

    async fn cancel_waiting_only(rig: Rig) {
        let svc = rig.service().await;
        let done = counter();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let mut r = counting("t.cancel", &done);
        let (st, rel, d2) = (
            Arc::clone(&started),
            Arc::clone(&release),
            Arc::clone(&done),
        );
        r.register("t.running", move |_| {
            let (st, rel, d2) = (Arc::clone(&st), Arc::clone(&rel), Arc::clone(&d2));
            async move {
                st.notify_one();
                rel.notified().await;
                d2.fetch_add(100, Ordering::SeqCst);
                Ok(())
            }
        })
        .unwrap();
        let w = svc.start(r, cfg(Duration::from_secs(3))).unwrap();

        // a delayed job is removed
        let id = svc
            .enqueue(
                "t.cancel",
                serde_json::Value::Null,
                EnqueueOptions::new().delay(Duration::from_millis(1200)),
            )
            .await
            .unwrap();
        svc.cancel(&id).await.unwrap();
        // cancelling an id nobody holds is fine
        svc.cancel("never-existed").await.unwrap();

        // a running job is left alone
        let run_id = svc
            .enqueue("t.running", serde_json::Value::Null, EnqueueOptions::new())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .expect("the job started");
        svc.cancel(&run_id).await.unwrap();
        release.notify_one();
        until("the running job to finish", || {
            done.load(Ordering::SeqCst) == 100
        })
        .await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(
            done.load(Ordering::SeqCst),
            100,
            "the cancelled delayed job never ran; the running one finished"
        );
        w.shutdown().await;
    }

    async fn shutdown_waits_for_running_job(rig: Rig) {
        let svc = rig.service().await;
        let started = Arc::new(Notify::new());
        let finished = counter();
        let mut r = JobRegistry::new();
        let (st, fin) = (Arc::clone(&started), Arc::clone(&finished));
        r.register("t.finishing", move |_| {
            let (st, fin) = (Arc::clone(&st), Arc::clone(&fin));
            async move {
                st.notify_one();
                tokio::time::sleep(Duration::from_millis(700)).await;
                fin.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })
        .unwrap();
        let w = svc.start(r, cfg(Duration::from_secs(10))).unwrap();
        svc.enqueue(
            "t.finishing",
            serde_json::Value::Null,
            EnqueueOptions::new(),
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .expect("started");
        w.shutdown().await;
        assert_eq!(
            finished.load(Ordering::SeqCst),
            1,
            "shutdown waited for the running job"
        );
    }

    async fn shutdown_honours_budget(rig: Rig) {
        let svc = rig.service().await;
        let started = Arc::new(Notify::new());
        let finished = counter();
        let mut r = JobRegistry::new();
        let (st, fin) = (Arc::clone(&started), Arc::clone(&finished));
        r.register("t.stuck", move |_| {
            let (st, fin) = (Arc::clone(&st), Arc::clone(&fin));
            async move {
                st.notify_one();
                tokio::time::sleep(Duration::from_secs(20)).await;
                fin.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })
        .unwrap();
        let w = svc.start(r, cfg(Duration::from_millis(500))).unwrap();
        svc.enqueue("t.stuck", serde_json::Value::Null, EnqueueOptions::new())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .expect("started");
        let t0 = Instant::now();
        w.shutdown().await;
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "shutdown returned after the budget, not after the job ({:?})",
            t0.elapsed()
        );
        assert_eq!(finished.load(Ordering::SeqCst), 0);
    }

    async fn schedule_tick_fires_once_across_processes(rig: Rig) {
        if rig.driver == "memory" {
            return; // the memory driver is one process by design
        }
        let ids = Arc::new(Mutex::new(Vec::<String>::new()));
        let mk = |ids: &Arc<Mutex<Vec<String>>>| {
            let mut r = JobRegistry::new();
            let ids = Arc::clone(ids);
            r.register("t.tick", move |job| {
                let ids = Arc::clone(&ids);
                async move {
                    ids.lock().unwrap().push(job.id);
                    Ok(())
                }
            })
            .unwrap();
            r.schedule(
                "every-second",
                "* * * * * *",
                "t.tick",
                &serde_json::json!({}),
            )
            .unwrap();
            r
        };
        let (a, b) = (rig.service().await, rig.service().await);
        let wa = a.start(mk(&ids), cfg(Duration::from_secs(2))).unwrap();
        let wb = b.start(mk(&ids), cfg(Duration::from_secs(2))).unwrap();
        tokio::time::sleep(Duration::from_millis(3600)).await;
        // stop firing, then let what was enqueued drain
        tokio::time::sleep(Duration::from_millis(600)).await;
        wa.shutdown().await;
        wb.shutdown().await;
        let ids = ids.lock().unwrap();
        assert!(ids.len() >= 2, "ticks fired: {ids:?}");
        let mut uniq = ids.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(
            uniq.len(),
            ids.len(),
            "two processes, each tick ran once: {ids:?}"
        );
        assert!(ids.iter().all(|i| i.starts_with("schedule:every-second:")));
    }
}
