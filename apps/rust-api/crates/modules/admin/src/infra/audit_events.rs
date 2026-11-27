//! The sqlx read of `admin_audit_events`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::ids;
use rb_kernel_db::{Conn, DbError};
use serde_json::Value;

use super::store::PgStore;
use crate::app::{AuditFilter, AuditLogRepository, AuditRow};

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    actor_id: Option<String>,
    actor_email: Option<String>,
    action: String,
    entity_type: String,
    entity_id: Option<String>,
    target_user_id: Option<String>,
    before_state: Option<Value>,
    after_state: Option<Value>,
    request_id: Option<String>,
    created_at: DateTime<Utc>,
}

impl From<Row> for AuditRow {
    fn from(r: Row) -> Self {
        Self {
            id: r.id,
            actor_id: r.actor_id,
            actor_email: r.actor_email,
            action: r.action,
            entity_type: r.entity_type,
            entity_id: r.entity_id,
            target_user_id: r.target_user_id,
            before: r.before_state,
            after: r.after_state,
            request_id: r.request_id,
            created_at: r.created_at,
        }
    }
}

#[async_trait]
impl AuditLogRepository for PgStore {
    async fn query_audit(
        &self,
        conn: Conn<'_>,
        f: &AuditFilter,
        after_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AuditRow>, DbError> {
        // A malformed id never matches.
        let bad = |s: &Option<String>| s.as_deref().is_some_and(|s| !ids::valid(s));
        if bad(&f.actor_id) || bad(&f.target_user_id) || after_id.is_some_and(|s| !ids::valid(s)) {
            return Ok(Vec::new());
        }
        // UUID v7: `id desc` is newest first and doubles as the keyset.
        let q = sqlx::query_as::<_, Row>(
            "SELECT e.id::text AS id, e.actor_id::text AS actor_id, a.email AS actor_email, \
             e.action, e.entity_type, e.entity_id, e.target_user_id::text AS target_user_id, \
             e.before_state, e.after_state, e.request_id, e.created_at \
             FROM admin_audit_events e LEFT JOIN admin_accounts a ON a.id = e.actor_id \
             WHERE ($1::uuid IS NULL OR e.actor_id = $1::uuid) \
             AND ($2::uuid IS NULL OR e.target_user_id = $2::uuid) \
             AND ($3::text IS NULL OR e.action = $3) \
             AND ($4::timestamptz IS NULL OR e.created_at >= $4) \
             AND ($5::timestamptz IS NULL OR e.created_at <= $5) \
             AND ($6::uuid IS NULL OR e.id < $6::uuid) \
             ORDER BY e.id DESC LIMIT $7",
        )
        .bind(f.actor_id.as_deref())
        .bind(f.target_user_id.as_deref())
        .bind(f.action.as_deref())
        .bind(f.from)
        .bind(f.to)
        .bind(after_id)
        .bind(limit);
        let mut g = conn.acquire().await?;
        let rows = q.fetch_all(&mut *g).await.map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use chrono::Duration;
    use rb_kernel_core::ids;

    use super::*;

    async fn insert(
        db: &rb_kernel_db::Db,
        actor: Option<&str>,
        action: &str,
        target: Option<&str>,
        at: DateTime<Utc>,
    ) -> String {
        let id = ids::new_string();
        sqlx::query(
            "INSERT INTO admin_audit_events (id, actor_id, action, entity_type, target_user_id, \
             before_state, created_at) VALUES ($1::uuid, $2::uuid, $3, 'user', $4::uuid, '{\"a\":1}', $5)",
        )
        .bind(&id)
        .bind(actor)
        .bind(action)
        .bind(target)
        .bind(at)
        .execute(db.pool())
        .await
        .unwrap();
        id
    }

    #[tokio::test]
    async fn audit_events_repo() {
        let Some(db) = rb_kernel_testkit::db() else {
            return;
        };
        let email = rb_kernel_testkit::email("audit");
        let actor = rb_kernel_testkit::seed_staff(&db, &email, "admin", "x", None).await;
        let target = rb_kernel_testkit::seed_user(&db, &rb_kernel_testkit::email("t")).await;
        let (a1, a2) = (
            format!("t.one.{}", ids::new_string()),
            format!("t.two.{}", ids::new_string()),
        );
        let now = Utc::now();
        let e1 = insert(
            &db,
            Some(&actor),
            &a1,
            Some(&target),
            now - Duration::hours(3),
        )
        .await;
        let e2 = insert(
            &db,
            Some(&actor),
            &a2,
            Some(&target),
            now - Duration::hours(2),
        )
        .await;
        let e3 = insert(&db, None, &a1, None, now - Duration::hours(1)).await;
        let repo = PgStore;
        let q = |f: AuditFilter, after: Option<String>, limit: i64| {
            let db = &db;
            let repo = &repo;
            async move {
                repo.query_audit(db.conn(), &f, after.as_deref(), limit)
                    .await
                    .unwrap()
            }
        };

        // actor filter: newest first, actor email joined.
        let rows = q(
            AuditFilter {
                actor_id: Some(actor.clone()),
                ..Default::default()
            },
            None,
            10,
        )
        .await;
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            [e2.as_str(), e1.as_str()]
        );
        assert_eq!(rows[0].actor_email.as_deref(), Some(email.as_str()));
        assert_eq!(rows[0].before, Some(serde_json::json!({"a": 1})));
        // target filter, action filter (a null actor has no email).
        let rows = q(
            AuditFilter {
                target_user_id: Some(target.clone()),
                ..Default::default()
            },
            None,
            10,
        )
        .await;
        assert_eq!(rows.len(), 2);
        let rows = q(
            AuditFilter {
                action: Some(a1.clone()),
                ..Default::default()
            },
            None,
            10,
        )
        .await;
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            [e3.as_str(), e1.as_str()]
        );
        assert_eq!(rows[0].actor_email, None);
        // date range.
        let f = AuditFilter {
            action: Some(a1.clone()),
            from: Some(now - Duration::hours(2)),
            to: Some(now),
            ..Default::default()
        };
        assert_eq!(q(f, None, 10).await.len(), 1);
        // keyset: after the newest id, with a limit.
        let f = AuditFilter {
            action: Some(a1.clone()),
            ..Default::default()
        };
        let rows = q(f, Some(e3.clone()), 1).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, e1);
        // a malformed id never matches.
        let f = AuditFilter {
            actor_id: Some("nope".into()),
            ..Default::default()
        };
        assert!(q(f, None, 10).await.is_empty());
    }
}
