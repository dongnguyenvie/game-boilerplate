//! `rb_infra_audit`: the admin audit log (`admin_audit_events`).
//!
//! [`AuditWriter::write`] takes the caller's `&mut Tx`, so a change and its audit row commit
//! together and a failed write fails the transaction (`kernel/db`). Drivers:
//! [`PostgresAuditWriter`] (the `admin_audit_events` table) and [`MemoryAuditWriter`] (tests,
//! OpenAPI dump: records the event, touches no database).
//!
//! The actor IP and user agent are hashed (SHA-256 hex) and never stored raw; before/after states
//! are redacted by the caller.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use rb_kernel_db::Tx;
use uuid::Uuid;

/// One audit row.
#[derive(Debug, Clone, Default)]
pub struct AuditEvent {
    /// Generated (UUID v7) when `None`.
    pub id: Option<Uuid>,
    /// The admin account; `None` for system events.
    pub actor_id: Option<Uuid>,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<String>,
    pub target_user_id: Option<Uuid>,
    /// The request id of the call (the caller sets it).
    pub request_id: Option<String>,
    pub before_state: Option<serde_json::Value>,
    pub after_state: Option<serde_json::Value>,
    /// Raw; hashed by the writer.
    pub actor_ip: Option<String>,
    /// Raw; hashed by the writer.
    pub user_agent: Option<String>,
    /// Now when `None`.
    pub created_at: Option<DateTime<Utc>>,
}

/// Why a write failed.
#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("audit: {0}")]
    Db(#[from] rb_kernel_db::DbError),
}

/// A boxed future, so [`AuditWriter`] stays object safe (`Arc<dyn AuditWriter>` in Deps).
pub type AuditFuture<'a> = Pin<Box<dyn Future<Output = Result<(), AuditError>> + Send + 'a>>;

/// Appends events inside the caller's transaction.
pub trait AuditWriter: Send + Sync {
    fn write<'a, 'c>(&'a self, tx: &'a mut Tx<'c>, event: AuditEvent) -> AuditFuture<'a>
    where
        'c: 'a;
}

fn hashed(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty())
        .map(|s| rb_infra_security::sha256_hex(s.as_bytes()))
}

/// Writes to `admin_audit_events` on the transaction's connection.
#[derive(Debug, Clone, Copy, Default)]
pub struct PostgresAuditWriter;

impl AuditWriter for PostgresAuditWriter {
    fn write<'a, 'c>(&'a self, tx: &'a mut Tx<'c>, e: AuditEvent) -> AuditFuture<'a>
    where
        'c: 'a,
    {
        Box::pin(async move {
            let id = match e.id {
                Some(id) => id,
                None => rb_kernel_core::ids::new(),
            };
            let created_at = e.created_at.unwrap_or_else(Utc::now);
            sqlx::query(
                "INSERT INTO admin_audit_events \
                 (id, actor_id, action, entity_type, entity_id, target_user_id, request_id, \
                  before_state, after_state, actor_ip_hash, user_agent_hash, created_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            )
            .bind(id)
            .bind(e.actor_id)
            .bind(&e.action)
            .bind(&e.entity_type)
            .bind(e.entity_id.as_deref().filter(|s| !s.is_empty()))
            .bind(e.target_user_id)
            .bind(e.request_id.as_deref().filter(|s| !s.is_empty()))
            .bind(e.before_state.as_ref())
            .bind(e.after_state.as_ref())
            .bind(hashed(e.actor_ip.as_deref()))
            .bind(hashed(e.user_agent.as_deref()))
            .bind(created_at)
            .execute(tx.executor())
            .await
            .map_err(rb_kernel_db::DbError::from_sqlx)?;
            Ok(())
        })
    }
}

/// Records events in memory; the transaction is ignored.
#[derive(Debug, Default)]
pub struct MemoryAuditWriter {
    events: Mutex<Vec<AuditEvent>>,
}

impl MemoryAuditWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// The events written so far.
    pub fn events(&self) -> Vec<AuditEvent> {
        self.events.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl AuditWriter for MemoryAuditWriter {
    fn write<'a, 'c>(&'a self, _tx: &'a mut Tx<'c>, event: AuditEvent) -> AuditFuture<'a>
    where
        'c: 'a,
    {
        Box::pin(async move {
            if let Ok(mut g) = self.events.lock() {
                g.push(event);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use rb_kernel_db::{Db, DbOptions};
    use sqlx::Row as _;

    use super::*;

    /// Postgres migrated by `rb_bin_cli migrate` (`TEST_DATABASE_URL`); the integration tests
    /// report and return when it is not set.
    async fn db() -> Option<Db> {
        let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
            eprintln!("TEST_DATABASE_URL not set: integration test skipped");
            return None;
        };
        let mut o = DbOptions::new(url);
        o.min_connections = 0;
        Some(Db::connect_lazy(&o).unwrap())
    }

    fn event(action: &str) -> AuditEvent {
        AuditEvent {
            action: action.to_owned(),
            entity_type: "user".into(),
            ..AuditEvent::default()
        }
    }

    async fn count(db: &Db, action: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM admin_audit_events WHERE action = $1")
            .bind(action)
            .fetch_one(db.pool())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn postgres_write_joins_tx() {
        let Some(db) = db().await else { return };
        let (commit, rollback) = (
            format!("t-commit-{}", Uuid::now_v7()),
            format!("t-rb-{}", Uuid::now_v7()),
        );
        let w = PostgresAuditWriter;
        let mut tx = db.begin().await.unwrap();
        w.write(&mut tx, event(&commit)).await.unwrap();
        // not visible outside the transaction until it commits
        assert_eq!(count(&db, &commit).await, 0);
        tx.commit().await.unwrap();
        assert_eq!(count(&db, &commit).await, 1);
        // dropped without commit: the audit row goes with it
        let mut tx = db.begin().await.unwrap();
        w.write(&mut tx, event(&rollback)).await.unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(count(&db, &rollback).await, 0);
        // a failed write (a duplicate id) is an `AuditError::Db`, so the caller's `?` fails the tx
        let id = Uuid::now_v7();
        let mut tx = db.begin().await.unwrap();
        let mut e = event(&rollback);
        e.id = Some(id);
        w.write(&mut tx, e.clone()).await.unwrap();
        assert!(matches!(w.write(&mut tx, e).await, Err(AuditError::Db(_))));
    }

    #[tokio::test]
    async fn postgres_hashes_ip_and_agent() {
        let Some(db) = db().await else { return };
        let action = format!("t-hash-{}", Uuid::now_v7());
        let mut tx = db.begin().await.unwrap();
        let actor = Uuid::now_v7();
        let target = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO admin_accounts (id, email, password_hash, role, updated_at) \
             VALUES ($1, $2, 'x', 'ADMIN', now())",
        )
        .bind(actor)
        .bind(format!("{actor}@audit.test"))
        .execute(db.pool())
        .await
        .unwrap();
        PostgresAuditWriter
            .write(
                &mut tx,
                AuditEvent {
                    actor_id: Some(actor),
                    entity_id: Some("e-1".into()),
                    target_user_id: Some(target),
                    request_id: Some("req-1".into()),
                    before_state: Some(serde_json::json!({"a": 1})),
                    after_state: Some(serde_json::json!({"a": 2})),
                    actor_ip: Some("203.0.113.9".into()),
                    user_agent: Some("Mozilla/5.0".into()),
                    ..event(&action)
                },
            )
            .await
            .unwrap();
        // empty ids and empty ip / agent store NULL
        let empty = format!("{action}-empty");
        PostgresAuditWriter
            .write(
                &mut tx,
                AuditEvent {
                    entity_id: Some(String::new()),
                    request_id: Some(String::new()),
                    actor_ip: Some(String::new()),
                    user_agent: None,
                    ..event(&empty)
                },
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let row = sqlx::query(
            "SELECT actor_id, entity_id, target_user_id, request_id, before_state, after_state, \
             actor_ip_hash, user_agent_hash, created_at FROM admin_audit_events WHERE action = $1",
        )
        .bind(&action)
        .fetch_one(db.pool())
        .await
        .unwrap();
        let ip: String = row.get("actor_ip_hash");
        let ua: String = row.get("user_agent_hash");
        assert_eq!(ip, rb_infra_security::sha256_hex(b"203.0.113.9"));
        assert_eq!(ua, rb_infra_security::sha256_hex(b"Mozilla/5.0"));
        assert_eq!(ip.len(), 64);
        assert_ne!(ip, "203.0.113.9");
        assert_eq!(row.get::<Uuid, _>("actor_id"), actor);
        assert_eq!(row.get::<Uuid, _>("target_user_id"), target);
        assert_eq!(row.get::<String, _>("entity_id"), "e-1");
        assert_eq!(row.get::<String, _>("request_id"), "req-1");
        assert_eq!(
            row.get::<serde_json::Value, _>("after_state"),
            serde_json::json!({"a": 2})
        );
        assert!(row.get::<DateTime<Utc>, _>("created_at") <= Utc::now());
        let row = sqlx::query(
            "SELECT id, actor_id, entity_id, request_id, actor_ip_hash, user_agent_hash \
             FROM admin_audit_events WHERE action = $1",
        )
        .bind(&empty)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert!(row.get::<Option<Uuid>, _>("actor_id").is_none());
        for c in [
            "entity_id",
            "request_id",
            "actor_ip_hash",
            "user_agent_hash",
        ] {
            assert!(
                row.get::<Option<String>, _>(c).is_none(),
                "{c} should be NULL"
            );
        }
        // a generated id is a UUID v7
        assert_eq!(row.get::<Uuid, _>("id").get_version_num(), 7);
    }

    #[tokio::test]
    async fn rows_match_go_shape() {
        let Some(db) = db().await else { return };
        // the columns the Rust writer fills are exactly the table's columns
        let cols: Vec<String> = sqlx::query_scalar(
            "SELECT column_name FROM information_schema.columns \
             WHERE table_name = 'admin_audit_events' ORDER BY ordinal_position",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(
            cols,
            [
                "id",
                "actor_id",
                "action",
                "entity_type",
                "entity_id",
                "target_user_id",
                "request_id",
                "before_state",
                "after_state",
                "actor_ip_hash",
                "user_agent_hash",
                "created_at"
            ]
        );
        // a minimal row (only the NOT NULL columns, the rest NULL / default) and a Rust row read
        // back through the same query
        let go = format!("t-go-{}", Uuid::now_v7());
        sqlx::query(
            "INSERT INTO admin_audit_events (id, action, entity_type) VALUES ($1, $2, 'user')",
        )
        .bind(Uuid::now_v7())
        .bind(&go)
        .execute(db.pool())
        .await
        .unwrap();
        let rs = format!("t-rs-{}", Uuid::now_v7());
        let mut tx = db.begin().await.unwrap();
        PostgresAuditWriter
            .write(&mut tx, event(&rs))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let q = "SELECT id, actor_id, action, entity_type, entity_id, target_user_id, request_id, \
                 before_state, after_state, actor_ip_hash, user_agent_hash, created_at \
                 FROM admin_audit_events WHERE action = $1";
        let (g, r) = (
            sqlx::query(q).bind(&go).fetch_one(db.pool()).await.unwrap(),
            sqlx::query(q).bind(&rs).fetch_one(db.pool()).await.unwrap(),
        );
        for c in [
            "actor_id",
            "entity_id",
            "target_user_id",
            "request_id",
            "actor_ip_hash",
            "user_agent_hash",
        ] {
            assert_eq!(
                g.get::<Option<String>, _>(c).is_none(),
                r.get::<Option<String>, _>(c).is_none(),
                "{c}"
            );
        }
        assert_eq!(
            g.get::<String, _>("entity_type"),
            r.get::<String, _>("entity_type")
        );
        assert_eq!(g.get::<Option<serde_json::Value>, _>("before_state"), None);
        assert_eq!(r.get::<Option<serde_json::Value>, _>("before_state"), None);
    }

    #[tokio::test]
    async fn memory_writer_records_events() {
        let Some(db) = db().await else { return };
        let w = MemoryAuditWriter::new();
        assert!(w.events().is_empty());
        let mut tx = db.begin().await.unwrap();
        w.write(&mut tx, event("a")).await.unwrap();
        w.write(&mut tx, event("b")).await.unwrap();
        tx.rollback().await.unwrap();
        let got: Vec<String> = w.events().into_iter().map(|e| e.action).collect();
        assert_eq!(got, ["a", "b"]);
    }
}
