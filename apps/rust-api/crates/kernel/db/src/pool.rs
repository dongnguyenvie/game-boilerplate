//! The pool: sqlx `PgPool` behind [`Db`], connected lazily.

use std::str::FromStr;
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::conn::Conn;
use crate::error::DbError;
use crate::tx::Tx;

/// Pool settings. `rb_app` fills them from `rb_kernel_config::Config`; this crate reads
/// no env.
#[derive(Clone, Debug)]
pub struct DbOptions {
    /// Postgres URL (`postgres://user:pass@host:5432/db?sslmode=disable`).
    pub url: String,
    /// Upper bound of open connections (`DB_MAX_OPEN_CONNS`).
    pub max_connections: u32,
    /// Connections kept open when idle (`DB_MAX_IDLE_CONNS`).
    pub min_connections: u32,
    /// Longest wait for a free connection before the call fails.
    pub acquire_timeout: Duration,
    /// A connection older than this is closed and replaced (`DB_CONN_MAX_LIFETIME_S`).
    pub max_lifetime: Option<Duration>,
    /// An idle connection is closed after this long.
    pub idle_timeout: Option<Duration>,
    /// `statement_timeout` set on every pooled connection (`DB_STATEMENT_TIMEOUT_MS`).
    pub statement_timeout: Option<Duration>,
}

impl DbOptions {
    /// Options with the defaults for everything but the URL.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            max_connections: 20,
            min_connections: 10,
            acquire_timeout: Duration::from_secs(30),
            max_lifetime: Some(Duration::from_secs(1800)),
            idle_timeout: None,
            statement_timeout: Some(Duration::from_millis(10_000)),
        }
    }
}

/// The application's Postgres pool. Cheap to clone (an `Arc` inside).
///
/// A use case receives `Db` through `Deps` and either passes [`Db::conn`] to a read that runs
/// alone or opens a transaction with [`Db::begin`] / [`crate::in_tx`].
#[derive(Clone, Debug)]
pub struct Db {
    pool: PgPool,
}

impl Db {
    /// Builds the pool without connecting: the first query opens the first connection, so boot
    /// and the commands that never query need no database. Fails only on a malformed URL.
    pub fn connect_lazy(opts: &DbOptions) -> Result<Self, DbError> {
        let mut connect = PgConnectOptions::from_str(&opts.url).map_err(DbError::from_sqlx)?;
        if let Some(timeout) = opts.statement_timeout {
            connect = connect.options([("statement_timeout", timeout.as_millis())]);
        }
        let pool = PgPoolOptions::new()
            .max_connections(opts.max_connections)
            .min_connections(opts.min_connections.min(opts.max_connections))
            .acquire_timeout(opts.acquire_timeout)
            .max_lifetime(opts.max_lifetime)
            .idle_timeout(opts.idle_timeout)
            .connect_lazy_with(connect);
        Ok(Self { pool })
    }

    /// Wraps an existing pool (tests, testkit).
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Opens a transaction on one pooled connection.
    pub async fn begin(&self) -> Result<Tx<'static>, DbError> {
        let inner = self.pool.begin().await.map_err(DbError::from_sqlx)?;
        Ok(Tx::new(inner))
    }

    /// The pool as a [`Conn`], for a repository call that runs outside a transaction.
    pub fn conn(&self) -> Conn<'_> {
        Conn::Pool(&self.pool)
    }

    /// The raw pool, for infrastructure that drives sqlx itself (readiness probe, outbox relay,
    /// the apalis postgres storage). Modules never call it.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Closes every connection; the process shutdown calls it last.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}
