//! Redis driver (apalis-redis): jobs persist in Redis, so any number of processes enqueue and any
//! number of worker processes run them. Keys live under `REDIS_KEY_PREFIX`.
//!
//! apalis-redis keeps the jobs (namespace `<prefix>queue:jobs`); the wrapper keeps three kinds of
//! keys with the workspace `redis` client:
//! - `<prefix>queue:job:<id>`: the dedupe hold, `SET NX` on enqueue (TTL = delay + a day), deleted
//!   when the job is done, dead or cancelled.
//! - `<prefix>queue:schedule:<id>:<tick>`: the tick claim, `SET NX` with a day's TTL, so a tick
//!   fires once across processes.
//! - `<prefix>queue:cancel:<id>`: a cancel marker (7 days); the worker skips and deletes it on
//!   delivery. apalis-redis has no delete by id, so cancel is a marker; it also skips a retry of a
//!   job that was running when cancelled.
//! - `<prefix>queue:cleanup:last`: the last cleanup run (JSON, 7 days).
//!
//! apalis-redis never deletes a finished job: the payload stays in the job data hash, the result
//! in `<hash>::result` and the id in the done (or dead) set. A cleanup, claimed once per tick
//! across processes, removes the entries older than the retention in batches (see [`CleanupOptions`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use apalis::prelude::{Monitor, Storage, WorkerBuilder, WorkerBuilderExt, WorkerFactoryFn};
use apalis_redis::RedisStorage;
use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use tokio::sync::watch;

use crate::backend::{Backend, Dedupe, Dispatcher};
use crate::job::Envelope;
use crate::{BoxFuture, CleanupRun, QueueError, QueueStats, WorkerConfig};

const DAY_SECS: u64 = 86_400;
const CANCEL_TTL_SECS: u64 = 7 * DAY_SECS;
/// The last cleanup run is kept for a week; no entry means the cleanup has not run for that long.
const LAST_CLEANUP_TTL_SECS: u64 = 7 * DAY_SECS;
/// The schedule id of the cleanup tick claim (`queue:schedule:<id>:<tick>`).
const CLEANUP_SCHEDULE_ID: &str = "queue-redis-cleanup";

/// Removes up to `ARGV[2]` entries of the sorted set `KEYS[1]` scored at or below `ARGV[1]` from
/// the set, the job data hash `KEYS[2]` and its `::result` hash. Returns how many it removed.
const CLEANUP_SCRIPT: &str = r#"
local ids = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, ARGV[2])
local results = KEYS[2] .. '::result'
for _, id in ipairs(ids) do
  redis.call('HDEL', KEYS[2], id)
  redis.call('HDEL', results, id)
  redis.call('ZREM', KEYS[1], id)
end
return #ids
"#;

/// How the Redis driver drops finished jobs (`QUEUE_REDIS_CLEANUP_*`, `QUEUE_DONE_RETENTION_S`,
/// `QUEUE_DEAD_RETENTION_DAYS`).
#[derive(Debug, Clone, Copy)]
pub struct CleanupOptions {
    /// Time between runs; zero turns the cleanup off.
    pub interval: Duration,
    /// A done job is removed this long after it finished.
    pub done_retention: Duration,
    /// A dead job is removed this long after it died.
    pub dead_retention: Duration,
    /// Jobs removed per script call.
    pub batch: u32,
}

impl Default for CleanupOptions {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(3600),
            done_retention: Duration::from_secs(DAY_SECS),
            dead_retention: Duration::from_secs(7 * DAY_SECS),
            batch: 500,
        }
    }
}

/// Redis driver settings (`REDIS_URL`, `REDIS_KEY_PREFIX`).
#[derive(Debug, Clone)]
pub struct RedisOptions {
    pub url: String,
    pub key_prefix: String,
    /// How often an idle worker polls for due jobs.
    pub poll_interval: Duration,
    /// The cleanup of finished and dead jobs.
    pub cleanup: CleanupOptions,
}

impl RedisOptions {
    pub fn new(url: impl Into<String>, key_prefix: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            key_prefix: key_prefix.into(),
            poll_interval: Duration::from_secs(1),
            cleanup: CleanupOptions::default(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct RedisBackend {
    storage: RedisStorage<Envelope>,
    keys: ConnectionManager,
    prefix: String,
    /// The key names of the one job namespace (`<prefix>queue:jobs`), from apalis-redis itself.
    config: apalis_redis::Config,
    cleanup: CleanupOptions,
}

fn backend_err(e: impl std::fmt::Display) -> QueueError {
    QueueError::Backend(e.to_string())
}

impl RedisBackend {
    pub async fn connect(o: RedisOptions) -> Result<Self, QueueError> {
        let conn = apalis_redis::connect(o.url.clone())
            .await
            .map_err(backend_err)?;
        let config = apalis_redis::Config::default()
            .set_namespace(&format!("{}queue:jobs", o.key_prefix))
            .set_poll_interval(o.poll_interval)
            // apalis-redis moves due delayed jobs to the ready list only every 30s by default,
            // which would make every delay and retry backoff up to 30s late.
            .set_enqueue_scheduled(o.poll_interval);
        let storage = RedisStorage::new_with_config(conn, config.clone());
        let keys = redis::Client::open(o.url.as_str())
            .map_err(backend_err)?
            .get_connection_manager()
            .await
            .map_err(backend_err)?;
        Ok(Self {
            storage,
            keys,
            prefix: o.key_prefix,
            config,
            cleanup: o.cleanup,
        })
    }

    async fn set_nx(&self, key: String, ttl_secs: u64) -> Result<bool, QueueError> {
        let mut conn = self.keys.clone();
        let set: Option<String> = redis::cmd("SET")
            .arg(key)
            .arg(1)
            .arg("NX")
            .arg("EX")
            .arg(ttl_secs.max(1))
            .query_async(&mut conn)
            .await
            .map_err(backend_err)?;
        Ok(set.is_some())
    }

    async fn del(&self, key: String) -> Result<bool, QueueError> {
        let mut conn = self.keys.clone();
        let n: i64 = redis::cmd("DEL")
            .arg(key)
            .query_async(&mut conn)
            .await
            .map_err(backend_err)?;
        Ok(n > 0)
    }

    fn job_key(&self, id: &str) -> String {
        format!("{}queue:job:{id}", self.prefix)
    }

    fn last_cleanup_key(&self) -> String {
        format!("{}queue:cleanup:last", self.prefix)
    }

    /// Removes the done jobs older than the done retention and the dead jobs older than the dead
    /// retention, as of `now`, in batches of `cleanup.batch`, stopping early when `stop` turns
    /// true. Records the run for [`Self::stats`].
    pub async fn cleanup(
        &self,
        now: DateTime<Utc>,
        stop: &watch::Receiver<bool>,
    ) -> Result<CleanupRun, QueueError> {
        let started = Instant::now();
        let done_removed = self
            .sweep(
                &self.config.done_jobs_set(),
                now.timestamp() - secs(self.cleanup.done_retention),
                stop,
            )
            .await?;
        let dead_removed = self
            .sweep(
                &self.config.dead_jobs_set(),
                now.timestamp() - secs(self.cleanup.dead_retention),
                stop,
            )
            .await?;
        let run = CleanupRun {
            at: now,
            done_removed,
            dead_removed,
            took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        };
        let json = serde_json::to_string(&run).map_err(backend_err)?;
        let mut conn = self.keys.clone();
        let () = redis::cmd("SET")
            .arg(self.last_cleanup_key())
            .arg(json)
            .arg("EX")
            .arg(LAST_CLEANUP_TTL_SECS)
            .query_async(&mut conn)
            .await
            .map_err(backend_err)?;
        Ok(run)
    }

    /// One set: batches of [`CLEANUP_SCRIPT`] until a short batch. Returns how many jobs went.
    async fn sweep(
        &self,
        set: &str,
        cutoff: i64,
        stop: &watch::Receiver<bool>,
    ) -> Result<u64, QueueError> {
        let script = redis::Script::new(CLEANUP_SCRIPT);
        let data = self.config.job_data_hash();
        let batch = self.cleanup.batch.clamp(1, 1000);
        let mut conn = self.keys.clone();
        let mut total = 0u64;
        loop {
            let n: u64 = script
                .key(set)
                .key(&data)
                .arg(cutoff)
                .arg(batch)
                .invoke_async(&mut conn)
                .await
                .map_err(backend_err)?;
            total += n;
            if n < u64::from(batch) || *stop.borrow() {
                return Ok(total);
            }
            tokio::task::yield_now().await;
        }
    }

    /// The loop of the cleanup: at every interval boundary one process claims the tick and runs
    /// the cleanup; the first pass runs at start, so a deploy drains an old backlog at once.
    async fn cleanup_loop(self, mut stop: watch::Receiver<bool>) {
        let interval = i64::try_from(self.cleanup.interval.as_secs().max(1)).unwrap_or(3600);
        loop {
            let now = Utc::now();
            let tick = now.timestamp() - now.timestamp().rem_euclid(interval);
            match Backend::claim_tick(&self, CLEANUP_SCHEDULE_ID, tick).await {
                Ok(true) => match self.cleanup(now, &stop).await {
                    Ok(run) => tracing::info!(
                        done_removed = run.done_removed,
                        dead_removed = run.dead_removed,
                        took_ms = run.took_ms,
                        "queue: redis cleanup"
                    ),
                    Err(e) => tracing::error!(error = %e, "queue: redis cleanup failed"),
                },
                Ok(false) => {}
                Err(e) => tracing::warn!(error = %e, "queue: redis cleanup tick claim failed"),
            }
            let wait_ms = ((tick + interval) * 1000 - Utc::now().timestamp_millis()).max(1000);
            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(wait_ms.unsigned_abs())) => {}
                _ = stop.wait_for(|s| *s) => return,
            }
        }
    }

    async fn read_stats(&self) -> Result<QueueStats, QueueError> {
        let mut conn = self.keys.clone();
        let data = self.config.job_data_hash();
        let (done_jobs, dead_jobs, job_data, job_results, last): (
            u64,
            u64,
            u64,
            u64,
            Option<String>,
        ) = redis::pipe()
            .cmd("ZCARD")
            .arg(self.config.done_jobs_set())
            .cmd("ZCARD")
            .arg(self.config.dead_jobs_set())
            .cmd("HLEN")
            .arg(&data)
            .cmd("HLEN")
            .arg(format!("{data}::result"))
            .cmd("GET")
            .arg(self.last_cleanup_key())
            .query_async(&mut conn)
            .await
            .map_err(backend_err)?;
        Ok(QueueStats {
            driver: "redis",
            done_jobs,
            dead_jobs,
            job_data,
            job_results,
            last_cleanup: last.and_then(|j| serde_json::from_str(&j).ok()),
        })
    }
}

fn secs(d: Duration) -> i64 {
    i64::try_from(d.as_secs()).unwrap_or(i64::MAX)
}

impl Backend for RedisBackend {
    fn name(&self) -> &'static str {
        "redis"
    }

    fn maintenance(&self, stop: watch::Receiver<bool>) -> Option<BoxFuture<'static, ()>> {
        if self.cleanup.interval.is_zero() {
            return None;
        }
        Some(Box::pin(self.clone().cleanup_loop(stop)))
    }

    fn stats(&self) -> BoxFuture<'_, Result<Option<QueueStats>, QueueError>> {
        Box::pin(async move { self.read_stats().await.map(Some) })
    }

    fn push(
        &self,
        env: Envelope,
        run_at: Option<DateTime<Utc>>,
        dedupe: Dedupe,
    ) -> BoxFuture<'_, Result<String, QueueError>> {
        Box::pin(async move {
            let id = env.id.clone();
            if dedupe != Dedupe::None {
                let delay = run_at.map_or(0, |at| {
                    (at - Utc::now()).num_seconds().max(0).unsigned_abs()
                });
                if !self.set_nx(self.job_key(&id), delay + DAY_SECS).await? {
                    return Ok(id);
                }
            }
            let mut storage = self.storage.clone();
            let res = match run_at {
                Some(at) if at > Utc::now() => {
                    storage.schedule(env, at.timestamp()).await.map(drop)
                }
                _ => storage.push(env).await.map(drop),
            };
            if let Err(e) = res {
                if dedupe != Dedupe::None {
                    let _ = self.del(self.job_key(&id)).await;
                }
                return Err(backend_err(e));
            }
            Ok(id)
        })
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async move {
            let mut conn = self.keys.clone();
            let () = redis::cmd("SET")
                .arg(format!("{}queue:cancel:{id}", self.prefix))
                .arg(1)
                .arg("EX")
                .arg(CANCEL_TTL_SECS)
                .query_async(&mut conn)
                .await
                .map_err(backend_err)?;
            self.del(self.job_key(id)).await?;
            Ok(())
        })
    }

    fn claim_tick<'a>(
        &'a self,
        schedule_id: &'a str,
        tick: i64,
    ) -> BoxFuture<'a, Result<bool, QueueError>> {
        Box::pin(self.set_nx(
            format!("{}queue:schedule:{schedule_id}:{tick}", self.prefix),
            DAY_SECS,
        ))
    }

    fn begin<'a>(&'a self, env: &'a Envelope) -> BoxFuture<'a, Result<bool, QueueError>> {
        Box::pin(async move {
            let cancelled = self
                .del(format!("{}queue:cancel:{}", self.prefix, env.id))
                .await?;
            Ok(!cancelled)
        })
    }

    fn release<'a>(&'a self, env: &'a Envelope) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async move {
            if env.deduped {
                self.del(self.job_key(&env.id)).await?;
            }
            Ok(())
        })
    }

    fn run(
        &self,
        dispatcher: Arc<Dispatcher>,
        cfg: WorkerConfig,
        mut stop: watch::Receiver<bool>,
    ) -> Result<BoxFuture<'static, Result<(), QueueError>>, QueueError> {
        let worker = WorkerBuilder::new(super::worker_name("redis"))
            .concurrency(cfg.concurrency.max(1))
            .data(dispatcher)
            .backend(self.storage.clone())
            .build_fn(super::handle);
        let monitor = Monitor::new()
            .register(worker)
            .shutdown_timeout(cfg.shutdown_timeout);
        Ok(Box::pin(async move {
            monitor
                .run_with_signal(async move {
                    let _ = stop.wait_for(|s| *s).await;
                    Ok(())
                })
                .await
                .map_err(backend_err)
        }))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    //! The cleanup against a real Redis (`REDIS_URL`; skipped when unset). Each test has a key
    //! prefix of its own and deletes only the keys under it.

    use std::sync::atomic::{AtomicU32, Ordering};

    use redis::AsyncCommands;

    use super::*;
    use crate::{EnqueueOptions, JobRegistry, QueueExt, QueueService, WorkerConfig};

    const HOUR: i64 = 3600;

    struct Rig {
        url: String,
        prefix: String,
    }

    impl Rig {
        fn new() -> Option<Self> {
            Some(Self {
                url: std::env::var("REDIS_URL").ok()?,
                prefix: format!("rbtest:{}:", uuid::Uuid::now_v7()),
            })
        }

        async fn backend(&self, cleanup: CleanupOptions) -> RedisBackend {
            let mut o = RedisOptions::new(self.url.clone(), self.prefix.clone());
            o.poll_interval = Duration::from_millis(100);
            o.cleanup = cleanup;
            RedisBackend::connect(o).await.expect("connect redis")
        }

        async fn conn(&self) -> redis::aio::ConnectionManager {
            redis::Client::open(self.url.as_str())
                .unwrap()
                .get_connection_manager()
                .await
                .unwrap()
        }

        /// Deletes every key of this rig (SCAN by prefix, never KEYS).
        async fn drop_keys(&self) {
            let mut conn = self.conn().await;
            let keys: Vec<String> = {
                let mut it = conn
                    .scan_match::<_, String>(format!("{}*", self.prefix))
                    .await
                    .unwrap();
                let mut v = Vec::new();
                while let Some(k) = it.next_item().await {
                    v.push(k);
                }
                v
            };
            for k in keys {
                let _: () = conn.del(k).await.unwrap();
            }
        }
    }

    /// What `done_job.lua` / `kill_job.lua` write for a finished job.
    async fn seed(b: &RedisBackend, set: &str, id: &str, score: i64) {
        let mut conn = b.keys.clone();
        let data = b.config.job_data_hash();
        let _: () = conn.hset(&data, id, "payload").await.unwrap();
        let _: () = conn
            .hset(format!("{data}::result"), id, "result")
            .await
            .unwrap();
        let _: () = conn.zadd(set, id, score).await.unwrap();
    }

    async fn present(b: &RedisBackend, set: &str, id: &str) -> (bool, bool, bool) {
        let mut conn = b.keys.clone();
        let data = b.config.job_data_hash();
        (
            conn.zscore::<_, _, Option<i64>>(set, id)
                .await
                .unwrap()
                .is_some(),
            conn.hexists(&data, id).await.unwrap(),
            conn.hexists(format!("{data}::result"), id).await.unwrap(),
        )
    }

    fn opts(batch: u32) -> CleanupOptions {
        CleanupOptions {
            interval: Duration::from_secs(3600),
            done_retention: Duration::from_secs(24 * 3600),
            dead_retention: Duration::from_secs(7 * 24 * 3600),
            batch,
        }
    }

    #[tokio::test]
    async fn cleanup_removes_old_done_and_dead_jobs_and_keeps_fresh_ones() {
        let Some(rig) = Rig::new() else { return };
        let b = rig.backend(opts(2)).await;
        let (done, dead) = (b.config.done_jobs_set(), b.config.dead_jobs_set());
        let now = Utc::now();
        let t = now.timestamp();
        // Five old done jobs (three batches of two), one fresh; one old and one fresh dead job; a
        // dead job older than the done retention but younger than its own.
        for i in 0..5 {
            seed(&b, &done, &format!("old-{i}"), t - 25 * HOUR).await;
        }
        seed(&b, &done, "fresh", t - HOUR).await;
        seed(&b, &dead, "dead-old", t - 8 * 24 * HOUR).await;
        seed(&b, &dead, "dead-fresh", t - 2 * 24 * HOUR).await;

        let (_stop_tx, stop) = watch::channel(false);
        let run = b.cleanup(now, &stop).await.unwrap();
        assert_eq!((run.done_removed, run.dead_removed), (5, 1));

        for i in 0..5 {
            assert_eq!(
                present(&b, &done, &format!("old-{i}")).await,
                (false, false, false)
            );
        }
        assert_eq!(present(&b, &done, "fresh").await, (true, true, true));
        assert_eq!(present(&b, &dead, "dead-old").await, (false, false, false));
        assert_eq!(present(&b, &dead, "dead-fresh").await, (true, true, true));

        // A second run finds nothing, and stats report the sizes and the last run.
        let again = b.cleanup(now, &stop).await.unwrap();
        assert_eq!((again.done_removed, again.dead_removed), (0, 0));
        let stats = b.read_stats().await.unwrap();
        assert_eq!(
            (
                stats.done_jobs,
                stats.dead_jobs,
                stats.job_data,
                stats.job_results
            ),
            (1, 1, 2, 2)
        );
        assert_eq!(stats.last_cleanup.unwrap().done_removed, 0);

        // Every key the queue made has a TTL or is a queue structure; the last-run key has one.
        let mut conn = rig.conn().await;
        let ttl: i64 = conn.ttl(b.last_cleanup_key()).await.unwrap();
        assert!(ttl > 0, "the last-run key expires");
        rig.drop_keys().await;
    }

    #[tokio::test]
    async fn cleanup_drops_the_jobs_the_workers_finished() {
        let Some(rig) = Rig::new() else { return };
        // Real jobs: enqueue five, let the worker finish them, then age two and clean up.
        let mut o = RedisOptions::new(rig.url.clone(), rig.prefix.clone());
        o.poll_interval = Duration::from_millis(100);
        o.cleanup.interval = Duration::ZERO; // no background loop: the test runs the cleanup
        let service = QueueService::connect(crate::QueueDriver::Redis(o.clone()))
            .await
            .unwrap();
        let ran = Arc::new(AtomicU32::new(0));
        let mut registry = JobRegistry::new();
        let n = Arc::clone(&ran);
        registry
            .register("t.work", move |_| {
                let n = Arc::clone(&n);
                async move {
                    n.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            })
            .unwrap();
        let workers = service
            .start(
                registry,
                WorkerConfig {
                    concurrency: 2,
                    shutdown_timeout: Duration::from_secs(2),
                },
            )
            .unwrap();
        for i in 0..5 {
            service
                .enqueue_json(
                    "t.work",
                    &serde_json::json!({ "i": i }),
                    EnqueueOptions::new(),
                )
                .await
                .unwrap();
        }
        let b = rig.backend(opts(500)).await;
        let done = b.config.done_jobs_set();
        let mut conn = rig.conn().await;
        let end = Instant::now() + Duration::from_secs(15);
        while conn.zcard::<_, u64>(&done).await.unwrap() < 5 {
            assert!(Instant::now() < end, "five jobs finish");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        workers.shutdown().await;
        assert_eq!(ran.load(Ordering::SeqCst), 5);
        let data = b.config.job_data_hash();
        assert!(conn.hlen::<_, u64>(&data).await.unwrap() >= 5);
        assert_eq!(
            conn.hlen::<_, u64>(format!("{data}::result"))
                .await
                .unwrap(),
            5
        );

        // Age two of them past the retention.
        let ids: Vec<String> = conn.zrange(&done, 0, 1).await.unwrap();
        let t = Utc::now().timestamp();
        for id in &ids {
            let _: () = conn.zadd(&done, id, t - 25 * HOUR).await.unwrap();
        }
        let (_stop_tx, stop) = watch::channel(false);
        let run = b.cleanup(Utc::now(), &stop).await.unwrap();
        assert_eq!(run.done_removed, 2);
        assert_eq!(conn.zcard::<_, u64>(&done).await.unwrap(), 3);
        assert_eq!(
            conn.hlen::<_, u64>(format!("{data}::result"))
                .await
                .unwrap(),
            3
        );
        for id in &ids {
            assert_eq!(present(&b, &done, id).await, (false, false, false));
        }
        rig.drop_keys().await;
    }

    #[tokio::test]
    async fn one_process_claims_a_cleanup_tick() {
        let Some(rig) = Rig::new() else { return };
        // Two "processes" of the same deployment (own connections, same prefix) at one tick.
        let a = rig.backend(opts(500)).await;
        let c = rig.backend(opts(500)).await;
        let tick = 1_800_000_000;
        let (x, y) = tokio::join!(
            Backend::claim_tick(&a, CLEANUP_SCHEDULE_ID, tick),
            Backend::claim_tick(&c, CLEANUP_SCHEDULE_ID, tick),
        );
        let (x, y) = (x.unwrap(), y.unwrap());
        assert!(x ^ y, "exactly one claims the tick (got {x} and {y})");
        // The next tick is free again, and the claim expires.
        assert!(
            Backend::claim_tick(&a, CLEANUP_SCHEDULE_ID, tick + 3600)
                .await
                .unwrap()
        );
        let mut conn = rig.conn().await;
        let ttl: i64 = conn
            .ttl(format!(
                "{}queue:schedule:{CLEANUP_SCHEDULE_ID}:{tick}",
                rig.prefix
            ))
            .await
            .unwrap();
        assert!(ttl > 0);
        rig.drop_keys().await;
    }

    #[tokio::test]
    async fn the_cleanup_loop_runs_once_across_two_processes() {
        let Some(rig) = Rig::new() else { return };
        let a = rig.backend(opts(500)).await;
        let c = rig.backend(opts(500)).await;
        let (done, now) = (a.config.done_jobs_set(), Utc::now().timestamp());
        for i in 0..3 {
            seed(&a, &done, &format!("old-{i}"), now - 25 * HOUR).await;
        }
        let (stop_tx, stop) = watch::channel(false);
        let t1 = tokio::spawn(a.clone().cleanup_loop(stop.clone()));
        let t2 = tokio::spawn(c.cleanup_loop(stop));
        // Both loops pass the claim at start; only the winner records a run.
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if a.read_stats().await.unwrap().last_cleanup.is_some() {
                break;
            }
            assert!(Instant::now() < end, "a cleanup ran");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let stats = a.read_stats().await.unwrap();
        assert_eq!(
            stats.last_cleanup.unwrap().done_removed,
            3,
            "one run removed all three"
        );
        assert_eq!(stats.done_jobs, 0);
        stop_tx.send(true).unwrap();
        let _ = tokio::join!(t1, t2);
        rig.drop_keys().await;
    }
}
