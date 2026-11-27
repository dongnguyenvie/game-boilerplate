//! `adminAuditLog`: the append-only log, newest first (nothing here updates or deletes).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::{AppError, Page, PageInput, paging};
use rb_kernel_db::{Conn, DbError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::UseCases;

/// Narrows the audit log.
#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    pub actor_id: Option<String>,
    pub target_user_id: Option<String>,
    pub action: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
}

/// A log row with the actor's email.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRow {
    pub id: String,
    pub actor_id: Option<String>,
    pub actor_email: Option<String>,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<String>,
    pub target_user_id: Option<String>,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub request_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Reads `admin_audit_events`.
#[async_trait]
pub trait AuditLogRepository: Send + Sync {
    /// Rows newest first (UUID v7: `id desc`) whose id is below `after_id`, at most `limit`.
    async fn query_audit(
        &self,
        conn: Conn<'_>,
        filter: &AuditFilter,
        after_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AuditRow>, DbError>;
}

#[derive(Debug, Serialize, Deserialize)]
struct Cursor {
    /// The keyset key in the cursor is `ID`.
    #[serde(rename = "ID")]
    id: String,
}

impl UseCases {
    /// One page of the log, newest first (`audit:read`).
    pub async fn admin_audit_log(
        &self,
        filter: AuditFilter,
        page: &PageInput,
    ) -> Result<Page<AuditRow>, AppError> {
        let after: Option<Cursor> = page.after().map(paging::decode).transpose()?;
        let limit = i64::try_from(page.fetch_limit()).unwrap_or(i64::MAX);
        let rows = self
            .audit_log
            .query_audit(
                self.db.conn(),
                &filter,
                after.as_ref().map(|c| c.id.as_str()),
                limit,
            )
            .await?;
        paging::build(rows, page, |r| Cursor { id: r.id.clone() })
    }
}
