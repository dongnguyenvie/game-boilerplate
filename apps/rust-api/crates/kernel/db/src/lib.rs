//! `rb_kernel_db`: the database kernel of the Rust API.
//!
//! - [`Db`]: the sqlx Postgres pool, built lazily from [`DbOptions`] so a process that never
//!   queries (`/healthz`, `rb_bin_cli openapi`) needs no database.
//! - [`Tx`]: the only transaction carrier. A use case opens it with [`Db::begin`] or [`in_tx`] and
//!   passes `&mut Tx` to every repository, port or component method that must join it. Nesting is a
//!   savepoint ([`Tx::nested`]); dropping a `Tx` without [`Tx::commit`] rolls back.
//! - [`Tx::after_commit`]: work that is not a domain event (a realtime announce, a provider call),
//!   spawned once after the outermost commit, discarded by a rollback.
//! - [`Conn`]: what a repository method that may run inside or outside a transaction takes: the
//!   pool or the open transaction's connection, never both. Inside a transaction there is no way
//!   to reach the pool through it, so nothing asks for a second connection (a
//!   pool freeze).
//! - [`first`], [`DbError`] and [`map_constraint`]: one optional row, and the constraint name of a
//!   unique / foreign key / check violation turned into the caller's error (an `AppError`).
//! - [`MIGRATOR`], [`migrate_up`] and [`status`]: the sqlx migrations of `apps/rust-api/migrations`
//!   embedded in the binary, run by `rb_bin_cli migrate`.
//! - [`uuids`]: string ids as a typed `uuid[]` bind, so `col = ANY($1::uuid[])` uses the column's
//!   index.
//!
//! Queries are runtime `sqlx::query_as` with `FromRow`, never the `query!` macros, so no
//! gate needs a database.
//!
//! # A use case with two writes and an after-commit action
//!
//! ```no_run
//! use rb_kernel_db::{Db, DbError, Tx, in_tx};
//!
//! # #[derive(Debug)] struct AppError;
//! # impl From<DbError> for AppError { fn from(_: DbError) -> Self { AppError } }
//! # struct Announcer;
//! # impl Announcer { async fn announce(&self, _id: i64) {} }
//! // Repositories (in `infra/`) take `&mut Tx` when they must not run alone.
//! async fn insert_order(tx: &mut Tx<'_>, id: i64) -> Result<(), DbError> {
//!     let mut conn = tx.conn().acquire().await?;
//!     sqlx::query("INSERT INTO orders (id) VALUES ($1)")
//!         .bind(id)
//!         .execute(&mut *conn)
//!         .await?;
//!     Ok(())
//! }
//!
//! async fn insert_audit(tx: &mut Tx<'_>, id: i64) -> Result<(), DbError> {
//!     let mut conn = tx.conn().acquire().await?;
//!     sqlx::query("INSERT INTO audit (order_id) VALUES ($1)")
//!         .bind(id)
//!         .execute(&mut *conn)
//!         .await?;
//!     Ok(())
//! }
//!
//! // The use case (in `app/`): both writes commit together, the announce runs after the commit.
//! async fn place_order(
//!     db: &Db,
//!     announcer: std::sync::Arc<Announcer>,
//!     id: i64,
//! ) -> Result<i64, AppError> {
//!     in_tx(db, |tx| {
//!         Box::pin(async move {
//!             insert_order(tx, id).await?;
//!             insert_audit(tx, id).await?;
//!             tx.after_commit(async move { announcer.announce(id).await });
//!             Ok(id)
//!         })
//!     })
//!     .await
//! }
//! ```

mod conn;
mod error;
mod ids;
mod migrate;
mod pool;
mod tx;

pub use conn::{Conn, ConnGuard, first};
pub use error::{ConstraintKind, ConstraintRule, DbError, map_constraint};
pub use ids::uuids;
pub use migrate::{MIGRATOR, MigrationState, MigrationStatus, migrate_up, status};
pub use pool::{Db, DbOptions};
pub use tx::{Tx, TxFuture, in_tx};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    //! Transaction tests need Postgres: they run when `DATABASE_URL` is set (`scripts/test-stack.sh`)
    //! and skip with a note otherwise. Each test owns a table named after itself.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    fn url() -> Option<String> {
        let url = std::env::var("DATABASE_URL").ok().filter(|u| !u.is_empty());
        if url.is_none() {
            eprintln!("skipped: DATABASE_URL is not set");
        }
        url
    }

    async fn db_with(table: &str) -> Option<Db> {
        let mut opts = DbOptions::new(url()?);
        opts.max_connections = 4;
        opts.min_connections = 0;
        let db = Db::connect_lazy(&opts).unwrap();
        sqlx::query(&format!("DROP TABLE IF EXISTS {table}"))
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query(&format!(
            "CREATE TABLE {table} (id int PRIMARY KEY, n int NOT NULL CHECK (n >= 0), \
             ref_id int, CONSTRAINT {table}_ref_fk FOREIGN KEY (ref_id) REFERENCES {table}(id))"
        ))
        .execute(db.pool())
        .await
        .unwrap();
        Some(db)
    }

    async fn insert(tx: &mut Tx<'_>, table: &str, id: i32) -> Result<(), DbError> {
        sqlx::query(&format!("INSERT INTO {table} (id, n) VALUES ($1, 0)"))
            .bind(id)
            .execute(tx.executor())
            .await?;
        Ok(())
    }

    async fn ids(db: &Db, table: &str) -> Vec<i32> {
        sqlx::query_scalar(&format!("SELECT id FROM {table} ORDER BY id"))
            .fetch_all(db.pool())
            .await
            .unwrap()
    }

    async fn drop_table(db: &Db, table: &str) {
        sqlx::query(&format!("DROP TABLE IF EXISTS {table}"))
            .execute(db.pool())
            .await
            .unwrap();
    }

    /// Waits for spawned after-commit tasks.
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    fn counter() -> (Arc<AtomicUsize>, impl Fn() -> Arc<AtomicUsize>) {
        let c = Arc::new(AtomicUsize::new(0));
        let c2 = c.clone();
        (c, move || c2.clone())
    }

    #[tokio::test]
    async fn commit_runs_after_commit_once() {
        let t = "t_db_commit";
        let Some(db) = db_with(t).await else { return };
        let (hits, hook) = counter();
        let mut tx = db.begin().await.unwrap();
        insert(&mut tx, t, 1).await.unwrap();
        insert(&mut tx, t, 2).await.unwrap();
        let h = hook();
        tx.after_commit(async move {
            h.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "nothing runs before the commit"
        );
        assert!(
            ids(&db, t).await.is_empty(),
            "uncommitted rows are invisible"
        );
        tx.commit().await.unwrap();
        settle().await;
        assert_eq!(ids(&db, t).await, vec![1, 2]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        drop_table(&db, t).await;
    }

    #[tokio::test]
    async fn drop_rolls_back_and_discards_after_commit() {
        let t = "t_db_drop";
        let Some(db) = db_with(t).await else { return };
        let (hits, hook) = counter();
        {
            let mut tx = db.begin().await.unwrap();
            insert(&mut tx, t, 1).await.unwrap();
            let h = hook();
            tx.after_commit(async move {
                h.fetch_add(1, Ordering::SeqCst);
            });
        }
        settle().await;
        assert!(ids(&db, t).await.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        // an explicit rollback discards too
        let mut tx = db.begin().await.unwrap();
        insert(&mut tx, t, 2).await.unwrap();
        let h = hook();
        tx.after_commit(async move {
            h.fetch_add(1, Ordering::SeqCst);
        });
        tx.rollback().await.unwrap();
        settle().await;
        assert!(ids(&db, t).await.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        drop_table(&db, t).await;
    }

    #[tokio::test]
    async fn in_tx_rolls_back_on_err() {
        let t = "t_db_in_tx";
        let Some(db) = db_with(t).await else { return };
        let (hits, hook) = counter();
        let h = hook();
        let res: Result<(), DbError> = in_tx(&db, |tx| {
            Box::pin(async move {
                insert(tx, t, 1).await?;
                tx.after_commit(async move {
                    h.fetch_add(1, Ordering::SeqCst);
                });
                // a duplicate key fails the closure
                insert(tx, t, 1).await?;
                Ok(())
            })
        })
        .await;
        let err = res.unwrap_err();
        assert_eq!(err.constraint_kind(), Some(ConstraintKind::Unique));
        settle().await;
        assert!(ids(&db, t).await.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        let h = hook();
        let ok: Result<i32, DbError> = in_tx(&db, |tx| {
            Box::pin(async move {
                insert(tx, t, 7).await?;
                tx.after_commit(async move {
                    h.fetch_add(1, Ordering::SeqCst);
                });
                Ok(7)
            })
        })
        .await;
        assert_eq!(ok.unwrap(), 7);
        settle().await;
        assert_eq!(ids(&db, t).await, vec![7]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        drop_table(&db, t).await;
    }

    #[tokio::test]
    async fn nested_commit_defers_after_commit_to_outer() {
        let t = "t_db_nested_commit";
        let Some(db) = db_with(t).await else { return };
        let (hits, hook) = counter();
        let mut tx = db.begin().await.unwrap();
        insert(&mut tx, t, 1).await.unwrap();
        {
            let mut inner = tx.nested().await.unwrap();
            insert(&mut inner, t, 2).await.unwrap();
            let h = hook();
            inner.after_commit(async move {
                h.fetch_add(1, Ordering::SeqCst);
            });
            inner.commit().await.unwrap();
        }
        settle().await;
        assert_eq!(hits.load(Ordering::SeqCst), 0, "waits for the outer commit");
        tx.commit().await.unwrap();
        settle().await;
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(ids(&db, t).await, vec![1, 2]);

        // an outer rollback after a released savepoint discards both
        let mut tx = db.begin().await.unwrap();
        {
            let mut inner = tx.nested().await.unwrap();
            insert(&mut inner, t, 3).await.unwrap();
            let h = hook();
            inner.after_commit(async move {
                h.fetch_add(1, Ordering::SeqCst);
            });
            inner.commit().await.unwrap();
        }
        tx.rollback().await.unwrap();
        settle().await;
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(ids(&db, t).await, vec![1, 2]);
        drop_table(&db, t).await;
    }

    #[tokio::test]
    async fn nested_drop_rolls_back_to_savepoint() {
        let t = "t_db_nested_drop";
        let Some(db) = db_with(t).await else { return };
        let (hits, hook) = counter();
        let mut tx = db.begin().await.unwrap();
        insert(&mut tx, t, 1).await.unwrap();
        {
            let mut inner = tx.nested().await.unwrap();
            insert(&mut inner, t, 2).await.unwrap();
            let h = hook();
            inner.after_commit(async move {
                h.fetch_add(1, Ordering::SeqCst);
            });
            // dropped without commit
        }
        // the outer transaction is still usable and keeps its own writes
        insert(&mut tx, t, 3).await.unwrap();
        tx.commit().await.unwrap();
        settle().await;
        assert_eq!(ids(&db, t).await, vec![1, 3]);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        drop_table(&db, t).await;
    }

    #[tokio::test]
    async fn constraint_violations_map_by_name() {
        let t = "t_db_constraints";
        let Some(db) = db_with(t).await else { return };
        let mut tx = db.begin().await.unwrap();
        insert(&mut tx, t, 1).await.unwrap();
        tx.commit().await.unwrap();

        let run = |sql: String| {
            let db = db.clone();
            async move {
                sqlx::query(&sql)
                    .execute(db.pool())
                    .await
                    .map(|_| ())
                    .map_err(DbError::from_sqlx)
            }
        };
        let unique = run(format!("INSERT INTO {t} (id, n) VALUES (1, 0)"))
            .await
            .unwrap_err();
        assert_eq!(unique.constraint(), Some(format!("{t}_pkey").as_str()));
        assert_eq!(unique.constraint_kind(), Some(ConstraintKind::Unique));
        let fk = run(format!("INSERT INTO {t} (id, n, ref_id) VALUES (2, 0, 99)"))
            .await
            .unwrap_err();
        assert_eq!(fk.constraint(), Some(format!("{t}_ref_fk").as_str()));
        assert_eq!(fk.constraint_kind(), Some(ConstraintKind::ForeignKey));
        let check = run(format!("INSERT INTO {t} (id, n) VALUES (3, -1)"))
            .await
            .unwrap_err();
        assert_eq!(check.constraint(), Some(format!("{t}_n_check").as_str()));
        assert_eq!(check.constraint_kind(), Some(ConstraintKind::Check));
        // NOT NULL is not a mapped kind
        let other = run(format!("INSERT INTO {t} (id) VALUES (4)"))
            .await
            .unwrap_err();
        assert!(other.constraint().is_none());

        #[derive(Debug, PartialEq)]
        enum E {
            Taken,
            BadRef,
            Other,
        }
        impl From<DbError> for E {
            fn from(_: DbError) -> Self {
                E::Other
            }
        }
        let rules: [ConstraintRule<E>; 2] = [
            ("t_db_constraints_pkey", || E::Taken),
            ("t_db_constraints_ref_fk", || E::BadRef),
        ];
        assert_eq!(map_constraint(unique, &rules), E::Taken);
        assert_eq!(map_constraint(fk, &rules), E::BadRef);
        assert_eq!(
            map_constraint(check, &rules),
            E::Other,
            "unlisted constraint"
        );
        assert_eq!(map_constraint(other, &rules), E::Other);
        // the AppError boundary: 500 INTERNAL
        let app: rb_kernel_core::AppError = DbError::Other(sqlx::Error::PoolTimedOut).into();
        assert_eq!(app.status(), 500);
        drop_table(&db, t).await;
    }

    #[tokio::test]
    async fn lazy_pool_needs_no_database() {
        // nothing listens on port 1: building the pool must not connect
        let opts = DbOptions::new("postgres://u:p@127.0.0.1:1/none");
        let db = Db::connect_lazy(&opts).expect("a lazy pool never connects");
        assert_eq!(db.pool().size(), 0);
        assert!(Db::connect_lazy(&DbOptions::new("not a url")).is_err());
        let mut fast = DbOptions::new("postgres://u:p@127.0.0.1:1/none");
        fast.acquire_timeout = Duration::from_millis(300);
        let db = Db::connect_lazy(&fast).unwrap();
        assert!(db.begin().await.is_err(), "the first query is what fails");
    }

    #[tokio::test]
    async fn statement_timeout_on_each_connection() {
        let Some(url) = url() else { return };
        let mut opts = DbOptions::new(url);
        opts.max_connections = 3;
        opts.min_connections = 0;
        opts.statement_timeout = Some(Duration::from_millis(1234));
        let db = Db::connect_lazy(&opts).unwrap();
        // hold three connections at once so each one is a distinct pooled connection
        let mut held = Vec::new();
        for _ in 0..3 {
            held.push(db.pool().acquire().await.unwrap());
        }
        for conn in &mut held {
            let v: String = sqlx::query_scalar("SHOW statement_timeout")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(v, "1234ms");
        }
        drop(held);
        // a statement longer than the timeout is cancelled by the server
        let err = sqlx::query("SELECT pg_sleep(5)")
            .execute(db.pool())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("statement timeout"), "{err}");
        db.close().await;
    }
}
