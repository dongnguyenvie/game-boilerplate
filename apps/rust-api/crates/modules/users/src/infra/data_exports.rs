//! The `data_exports` repository, plus the reads of the member's identities and consents the
//! archive lists (`identities` and `consents` are shared with auth).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::enums::DataExportStatus;
use rb_kernel_db::{Conn, DbError, first};

use crate::app::exports::{ExportConsent, ExportIdentity};
use crate::app::{DataExport, DataExportRepository};

/// Postgres implementation of [`DataExportRepository`]. Stateless.
pub struct PgDataExports;

/// Every column the module reads; ids are cast to text.
const COLUMNS: &str = "id::text AS id, user_id::text AS user_id, status, requested_at, ready_at, \
    expires_at, storage_key";

#[derive(sqlx::FromRow)]
struct ExportRow {
    id: String,
    user_id: String,
    status: String,
    requested_at: DateTime<Utc>,
    ready_at: Option<DateTime<Utc>>,
    expires_at: Option<DateTime<Utc>>,
    storage_key: Option<String>,
}

impl From<ExportRow> for DataExport {
    fn from(r: ExportRow) -> Self {
        Self {
            id: r.id,
            user_id: r.user_id,
            status: r.status,
            requested_at: r.requested_at,
            ready_at: r.ready_at,
            expires_at: r.expires_at,
            storage_key: r.storage_key,
        }
    }
}

#[derive(sqlx::FromRow)]
struct IdentityRow {
    provider: String,
    email: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct ConsentRow {
    document: String,
    version: String,
    accepted_at: DateTime<Utc>,
    platform: Option<String>,
    app_version: Option<String>,
}

#[async_trait]
impl DataExportRepository for PgDataExports {
    async fn latest_export(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<DataExport>, DbError> {
        if !rb_kernel_core::ids::valid(user_id) {
            return Ok(None);
        }
        let row: Option<ExportRow> = first(
            conn,
            sqlx::query_as(&format!(
                "SELECT {COLUMNS} FROM data_exports WHERE user_id = $1::uuid \
                 ORDER BY requested_at DESC LIMIT 1"
            ))
            .bind(user_id),
        )
        .await?;
        Ok(row.map(Into::into))
    }

    async fn latest_counted_export(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<DataExport>, DbError> {
        if !rb_kernel_core::ids::valid(user_id) {
            return Ok(None);
        }
        let row: Option<ExportRow> = first(
            conn,
            sqlx::query_as(&format!(
                "SELECT {COLUMNS} FROM data_exports WHERE user_id = $1::uuid AND status <> $2 \
                 ORDER BY requested_at DESC LIMIT 1"
            ))
            .bind(user_id)
            .bind(DataExportStatus::Failed.as_str()),
        )
        .await?;
        Ok(row.map(Into::into))
    }

    async fn create_export(
        &self,
        conn: Conn<'_>,
        id: &str,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query(
            "INSERT INTO data_exports (id, user_id, status, requested_at, created_at) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $4)",
        )
        .bind(id)
        .bind(user_id)
        .bind(DataExportStatus::Pending.as_str())
        .bind(now)
        .execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn find_export(&self, conn: Conn<'_>, id: &str) -> Result<Option<DataExport>, DbError> {
        // A malformed id is no row: the uuid cast would fail the query instead.
        if !rb_kernel_core::ids::valid(id) {
            return Ok(None);
        }
        let row: Option<ExportRow> = first(
            conn,
            sqlx::query_as(&format!(
                "SELECT {COLUMNS} FROM data_exports WHERE id = $1::uuid"
            ))
            .bind(id),
        )
        .await?;
        Ok(row.map(Into::into))
    }

    async fn mark_export_ready(
        &self,
        conn: Conn<'_>,
        id: &str,
        ready_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
        key: &str,
        bucket: &str,
        size: i32,
    ) -> Result<(), DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query(
            "UPDATE data_exports SET status = $2, ready_at = $3, expires_at = $4, \
             storage_key = $5, bucket = $6, size_bytes = $7 WHERE id = $1::uuid",
        )
        .bind(id)
        .bind(DataExportStatus::Ready.as_str())
        .bind(ready_at)
        .bind(expires_at)
        .bind(key)
        .bind(bucket)
        .bind(size)
        .execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn mark_export_failed(&self, conn: Conn<'_>, id: &str) -> Result<(), DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query("UPDATE data_exports SET status = $2 WHERE id = $1::uuid AND status = $3")
            .bind(id)
            .bind(DataExportStatus::Failed.as_str())
            .bind(DataExportStatus::Pending.as_str())
            .execute(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn due_exports(
        &self,
        conn: Conn<'_>,
        now: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<DataExport>, DbError> {
        let mut guard = conn.acquire().await?;
        let rows: Vec<ExportRow> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM data_exports WHERE status = $1 AND expires_at <= $2 LIMIT $3"
        ))
        .bind(DataExportStatus::Ready.as_str())
        .bind(now)
        .bind(limit)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn mark_export_expired(&self, conn: Conn<'_>, id: &str) -> Result<(), DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query(
            "UPDATE data_exports SET status = $2, storage_key = NULL, bucket = NULL \
             WHERE id = $1::uuid",
        )
        .bind(id)
        .bind(DataExportStatus::Expired.as_str())
        .execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn identities_of(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<ExportIdentity>, DbError> {
        let mut guard = conn.acquire().await?;
        let rows: Vec<IdentityRow> = sqlx::query_as(
            "SELECT provider, email, created_at FROM identities WHERE user_id = $1::uuid \
             ORDER BY identities.created_at, identities.id",
        )
        .bind(user_id)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows
            .into_iter()
            .map(|r| ExportIdentity {
                provider: r.provider,
                email: r.email,
                created_at: r.created_at,
            })
            .collect())
    }

    async fn consents_of(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<ExportConsent>, DbError> {
        let mut guard = conn.acquire().await?;
        let rows: Vec<ConsentRow> = sqlx::query_as(
            "SELECT document, version, accepted_at, platform, app_version FROM consents \
             WHERE user_id = $1::uuid ORDER BY consents.accepted_at, consents.id",
        )
        .bind(user_id)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows
            .into_iter()
            .map(|r| ExportConsent {
                document: r.document,
                version: r.version,
                accepted_at: r.accepted_at,
                platform: r.platform,
                app_version: r.app_version,
            })
            .collect())
    }
}
