//! [`Conn`]: the pool or the open transaction's connection, never both.

use std::ops::{Deref, DerefMut};

use sqlx::pool::PoolConnection;
use sqlx::postgres::PgArguments;
use sqlx::query::QueryAs;
use sqlx::{FromRow, PgConnection, PgPool, Postgres};

use crate::error::DbError;
use crate::tx::Tx;

/// Where a repository method that may run inside or outside a transaction sends its query.
///
/// Built from [`crate::Db::conn`] (the pool) or [`Tx::conn`] (the transaction's connection). The
/// transaction case holds no path to the pool, so a repository called inside a transaction cannot
/// take a second connection. A method that must not run alone takes `&mut Tx` instead.
#[derive(Debug)]
pub enum Conn<'a> {
    /// No transaction: each acquire takes a connection from the pool.
    Pool(&'a PgPool),
    /// Inside a transaction: every query runs on its connection.
    Tx(&'a mut PgConnection),
}

impl<'a> From<&'a mut Tx<'_>> for Conn<'a> {
    fn from(tx: &'a mut Tx<'_>) -> Self {
        tx.conn()
    }
}

impl<'a> From<&'a crate::Db> for Conn<'a> {
    fn from(db: &'a crate::Db) -> Self {
        db.conn()
    }
}

impl<'a> Conn<'a> {
    /// The connection to run queries on: a pooled one (returned to the pool when the guard drops)
    /// or the transaction's own. Use it as `&mut *guard`, an `sqlx::Executor`.
    pub async fn acquire(self) -> Result<ConnGuard<'a>, DbError> {
        match self {
            Conn::Pool(pool) => Ok(ConnGuard::Pooled(
                pool.acquire().await.map_err(DbError::from_sqlx)?,
            )),
            Conn::Tx(conn) => Ok(ConnGuard::Borrowed(conn)),
        }
    }
}

/// A connection from [`Conn::acquire`]; derefs to `PgConnection`.
#[derive(Debug)]
pub enum ConnGuard<'a> {
    /// Taken from the pool for this call.
    Pooled(PoolConnection<Postgres>),
    /// The open transaction's connection.
    Borrowed(&'a mut PgConnection),
}

impl Deref for ConnGuard<'_> {
    type Target = PgConnection;

    fn deref(&self) -> &PgConnection {
        match self {
            ConnGuard::Pooled(conn) => conn,
            ConnGuard::Borrowed(conn) => conn,
        }
    }
}

impl DerefMut for ConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut PgConnection {
        match self {
            ConnGuard::Pooled(conn) => conn,
            ConnGuard::Borrowed(conn) => conn,
        }
    }
}

/// One optional row: `Ok(None)` when nothing matches, the row otherwise; database failures become
/// [`DbError`].
///
/// ```no_run
/// # use rb_kernel_db::{Conn, DbError, first};
/// #[derive(sqlx::FromRow)]
/// struct Row { id: i64 }
///
/// async fn find(conn: Conn<'_>, id: i64) -> Result<Option<Row>, DbError> {
///     first(conn, sqlx::query_as("SELECT id FROM orders WHERE id = $1").bind(id)).await
/// }
/// ```
pub async fn first<'q, T>(
    conn: Conn<'_>,
    query: QueryAs<'q, Postgres, T, PgArguments>,
) -> Result<Option<T>, DbError>
where
    T: for<'r> FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin,
{
    let mut guard = conn.acquire().await?;
    query
        .fetch_optional(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
}
