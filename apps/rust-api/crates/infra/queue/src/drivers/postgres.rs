//! Postgres driver (apalis-sql): jobs persist in `apalis.jobs`, so any number of processes
//! enqueue and any number of worker processes run them.
//!
//! - The apalis tables and functions are created by a SQL migration;
//!   this driver never runs the apalis migrations.
//! - All jobs share one apalis namespace ([`NAMESPACE`]); the job name is in the envelope.
//! - Dedupe: the enqueue takes a transaction-scoped advisory lock on the id, looks for a
//!   `Pending` or `Running` row whose envelope has that id (any row for a schedule tick), and
//!   inserts only when there is none.
//! - Cancel deletes the `Pending` rows of the id; a running row is left alone.
//! - Schedule ticks: the tick id `schedule:<id>:<tick>` deduped against every row, so the first
//!   process inserts it and the others find it.

use std::sync::Arc;
use std::time::Duration;

use apalis::prelude::{Monitor, TaskId, WorkerBuilder, WorkerBuilderExt, WorkerFactoryFn};
use apalis_sql::Config;
use apalis_sql::postgres::PostgresStorage;
use apalis_sql::sqlx::{self, PgPool, postgres::PgPoolOptions};
use chrono::{DateTime, Utc};
use tokio::sync::watch;

use crate::backend::{Backend, Dedupe, Dispatcher};
use crate::job::Envelope;
use crate::{BoxFuture, QueueError, WorkerConfig};

/// The apalis `job_type` of every job of this API.
pub(crate) const NAMESPACE: &str = "rb.jobs";

/// Postgres driver settings (`DB_URL`; the queue keeps its own small pool).
#[derive(Debug, Clone)]
pub struct PostgresOptions {
    pub url: String,
    pub max_connections: u32,
    /// How often an idle worker polls for due jobs.
    pub poll_interval: Duration,
}

impl PostgresOptions {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            max_connections: 5,
            poll_interval: Duration::from_secs(1),
        }
    }
}

pub(crate) struct PostgresBackend {
    pool: PgPool,
    storage: PostgresStorage<Envelope>,
}

fn backend_err(e: impl std::fmt::Display) -> QueueError {
    QueueError::Backend(e.to_string())
}

impl PostgresBackend {
    pub async fn connect(o: PostgresOptions) -> Result<Self, QueueError> {
        let pool = PgPoolOptions::new()
            .max_connections(o.max_connections)
            .connect(&o.url)
            .await
            .map_err(backend_err)?;
        let config = Config::new(NAMESPACE).set_poll_interval(o.poll_interval);
        let storage = PostgresStorage::new_with_config(pool.clone(), config);
        Ok(Self { pool, storage })
    }

    async fn insert(
        &self,
        env: Envelope,
        run_at: DateTime<Utc>,
        dedupe: Dedupe,
    ) -> Result<String, QueueError> {
        let id = env.id.clone();
        let body = serde_json::to_value(&env).map_err(|e| QueueError::Payload(e.to_string()))?;
        let mut tx = self.pool.begin().await.map_err(backend_err)?;
        if dedupe != Dedupe::None {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(format!("rb.queue:{id}"))
                .execute(&mut *tx)
                .await
                .map_err(backend_err)?;
            let (exists,): (bool,) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM apalis.jobs WHERE job_type = $1 AND job->>'id' = $2 \
                 AND ($3 OR status IN ('Pending', 'Running')))",
            )
            .bind(NAMESPACE)
            .bind(&id)
            .bind(dedupe == Dedupe::Ever)
            .fetch_one(&mut *tx)
            .await
            .map_err(backend_err)?;
            if exists {
                tx.commit().await.map_err(backend_err)?;
                return Ok(id);
            }
        }
        // The columns apalis-sql 0.7 writes in `push_request`; max_attempts 1 because the
        // wrapper owns retries.
        sqlx::query(
            "INSERT INTO apalis.jobs (job, id, job_type, status, attempts, max_attempts, run_at, priority) \
             VALUES ($1, $2, $3, 'Pending', 0, 1, $4, 0)",
        )
        .bind(body)
        .bind(TaskId::new().to_string())
        .bind(NAMESPACE)
        .bind(run_at)
        .execute(&mut *tx)
        .await
        .map_err(backend_err)?;
        tx.commit().await.map_err(backend_err)?;
        Ok(id)
    }
}

impl Backend for PostgresBackend {
    fn name(&self) -> &'static str {
        "postgres"
    }

    fn push(
        &self,
        env: Envelope,
        run_at: Option<DateTime<Utc>>,
        dedupe: Dedupe,
    ) -> BoxFuture<'_, Result<String, QueueError>> {
        Box::pin(self.insert(env, run_at.unwrap_or_else(Utc::now), dedupe))
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async move {
            sqlx::query("DELETE FROM apalis.jobs WHERE job_type = $1 AND job->>'id' = $2 AND status = 'Pending'")
                .bind(NAMESPACE)
                .bind(id)
                .execute(&self.pool)
                .await
                .map_err(backend_err)?;
            Ok(())
        })
    }

    fn claim_tick<'a>(
        &'a self,
        _schedule_id: &'a str,
        _tick: i64,
    ) -> BoxFuture<'a, Result<bool, QueueError>> {
        // The tick insert itself is the claim (Dedupe::Ever under the advisory lock).
        Box::pin(std::future::ready(Ok(true)))
    }

    fn begin<'a>(&'a self, _env: &'a Envelope) -> BoxFuture<'a, Result<bool, QueueError>> {
        // A cancelled job's row is gone, so it is never delivered.
        Box::pin(std::future::ready(Ok(true)))
    }

    fn release<'a>(&'a self, _env: &'a Envelope) -> BoxFuture<'a, Result<(), QueueError>> {
        // Dedupe reads row status; apalis marks the row done when the task returns.
        Box::pin(std::future::ready(Ok(())))
    }

    fn run(
        &self,
        dispatcher: Arc<Dispatcher>,
        cfg: WorkerConfig,
        mut stop: watch::Receiver<bool>,
    ) -> Result<BoxFuture<'static, Result<(), QueueError>>, QueueError> {
        let worker = WorkerBuilder::new(super::worker_name("postgres"))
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
