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

use std::sync::Arc;
use std::time::Duration;

use apalis::prelude::{Monitor, Storage, WorkerBuilder, WorkerBuilderExt, WorkerFactoryFn};
use apalis_redis::RedisStorage;
use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use tokio::sync::watch;

use crate::backend::{Backend, Dedupe, Dispatcher};
use crate::job::Envelope;
use crate::{BoxFuture, QueueError, WorkerConfig};

const DAY_SECS: u64 = 86_400;
const CANCEL_TTL_SECS: u64 = 7 * DAY_SECS;

/// Redis driver settings (`REDIS_URL`, `REDIS_KEY_PREFIX`).
#[derive(Debug, Clone)]
pub struct RedisOptions {
    pub url: String,
    pub key_prefix: String,
    /// How often an idle worker polls for due jobs.
    pub poll_interval: Duration,
}

impl RedisOptions {
    pub fn new(url: impl Into<String>, key_prefix: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            key_prefix: key_prefix.into(),
            poll_interval: Duration::from_secs(1),
        }
    }
}

pub(crate) struct RedisBackend {
    storage: RedisStorage<Envelope>,
    keys: ConnectionManager,
    prefix: String,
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
        let storage = RedisStorage::new_with_config(conn, config);
        let keys = redis::Client::open(o.url.as_str())
            .map_err(backend_err)?
            .get_connection_manager()
            .await
            .map_err(backend_err)?;
        Ok(Self {
            storage,
            keys,
            prefix: o.key_prefix,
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
}

impl Backend for RedisBackend {
    fn name(&self) -> &'static str {
        "redis"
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
