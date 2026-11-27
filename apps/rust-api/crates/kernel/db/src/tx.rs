//! [`Tx`]: the transaction carrier, its savepoints and its after-commit work.

use std::future::Future;
use std::pin::Pin;

use sqlx::{Acquire, PgConnection, Postgres, Transaction};

use crate::conn::Conn;
use crate::error::DbError;
use crate::pool::Db;

type Hook = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// An open transaction, or a savepoint inside one.
///
/// - Every query of a repository that joins it runs on its one connection ([`Tx::conn`],
///   [`Tx::executor`]).
/// - [`Tx::nested`] opens a savepoint: its commit releases it, its drop rolls back to it.
/// - [`Tx::after_commit`] queues work that runs once, spawned after the outermost commit.
/// - Dropping a `Tx` without [`Tx::commit`] rolls back (sqlx queues the `ROLLBACK` on the
///   connection) and discards its after-commit work.
#[must_use = "a Tx rolls back when dropped without commit"]
pub struct Tx<'c> {
    inner: Transaction<'c, Postgres>,
    hooks: Vec<Hook>,
    /// The enclosing transaction's queue when this is a savepoint.
    parent: Option<&'c mut Vec<Hook>>,
}

impl std::fmt::Debug for Tx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tx")
            .field("nested", &self.parent.is_some())
            .field("after_commit", &self.hooks.len())
            .finish_non_exhaustive()
    }
}

impl Tx<'static> {
    pub(crate) fn new(inner: Transaction<'static, Postgres>) -> Self {
        Self {
            inner,
            hooks: Vec::new(),
            parent: None,
        }
    }
}

impl<'c> Tx<'c> {
    /// The transaction as a [`Conn`], for a repository method that may also run on the pool.
    pub fn conn(&mut self) -> Conn<'_> {
        Conn::Tx(&mut self.inner)
    }

    /// The transaction's connection as an `sqlx::Executor` (`&mut PgConnection`), for a
    /// repository method that must not run alone. Infrastructure code only.
    pub fn executor(&mut self) -> &mut PgConnection {
        &mut self.inner
    }

    /// Opens a savepoint. The child borrows this `Tx` until it is committed or dropped.
    pub async fn nested(&mut self) -> Result<Tx<'_>, DbError> {
        let inner = (&mut self.inner)
            .begin()
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(Tx {
            inner,
            hooks: Vec::new(),
            parent: Some(&mut self.hooks),
        })
    }

    /// Queues work to run after the outermost commit: once, on a detached tokio task, so a client
    /// that leaves does not cancel it. A rollback, an error or a drop without commit discards it.
    /// For work that is not a domain event (a realtime announce, a provider call); domain events
    /// go through the outbox in the transaction itself.
    pub fn after_commit<F>(&mut self, work: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.hooks.push(Box::pin(work));
    }

    /// Takes a transaction-scoped advisory lock (`pg_advisory_xact_lock`), released at the end of
    /// the outermost transaction.
    pub async fn advisory_lock(&mut self, key: i64) -> Result<(), DbError> {
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(key)
            .execute(&mut *self.inner)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    /// Commits (outermost) or releases the savepoint (nested). After an outermost commit every
    /// queued after-commit work is spawned; a savepoint hands its queue to the enclosing `Tx`.
    pub async fn commit(self) -> Result<(), DbError> {
        let Tx {
            inner,
            hooks,
            parent,
        } = self;
        inner.commit().await.map_err(DbError::from_sqlx)?;
        match parent {
            Some(queue) => queue.extend(hooks),
            None => {
                for hook in hooks {
                    tokio::spawn(hook);
                }
            }
        }
        Ok(())
    }

    /// Rolls back now (or to the savepoint) and discards the queued after-commit work. Dropping
    /// the `Tx` does the same without waiting for the database.
    pub async fn rollback(self) -> Result<(), DbError> {
        self.inner.rollback().await.map_err(DbError::from_sqlx)
    }
}

/// The future an [`in_tx`] closure returns: boxed and `Send`, borrowing the `Tx`.
pub type TxFuture<'t, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 't>>;

/// Runs `f` in a new transaction: commit when it answers `Ok`, roll back when it answers `Err`
/// (the closure's error is returned; a failed rollback is only logged). A commit failure is
/// returned as `E::from(DbError)`.
///
/// The closure returns a boxed future (`Box::pin(async move { ... })`) so the borrow of `tx`
/// is expressible on stable Rust and the future stays `Send` for axum (an `async` closure
/// cannot promise `Send` yet).
///
/// ```no_run
/// # use rb_kernel_db::{Db, DbError, in_tx};
/// async fn rename(db: &Db, id: i64, name: String) -> Result<(), DbError> {
///     in_tx(db, |tx| Box::pin(async move {
///         sqlx::query("UPDATE things SET name = $2 WHERE id = $1")
///             .bind(id)
///             .bind(name)
///             .execute(tx.executor())
///             .await?;
///         Ok(())
///     }))
///     .await
/// }
/// ```
pub async fn in_tx<T, E, F>(db: &Db, f: F) -> Result<T, E>
where
    F: for<'t> FnOnce(&'t mut Tx<'static>) -> TxFuture<'t, T, E>,
    E: From<DbError>,
{
    let mut tx = db.begin().await?;
    match f(&mut tx).await {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback) = tx.rollback().await {
                tracing::warn!(error = %rollback, "rollback after a failed transaction failed");
            }
            Err(err)
        }
    }
}
