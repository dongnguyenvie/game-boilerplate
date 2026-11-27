//! The data export: the files of the member's archive, the `data_exports`
//! repository and the refusals of the three operations.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::{AppError, codes};
use rb_kernel_db::{Conn, DbError};
use serde_json::Value;

/// A row of `data_exports`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataExport {
    pub id: String,
    pub user_id: String,
    pub status: String,
    pub requested_at: DateTime<Utc>,
    pub ready_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub storage_key: Option<String>,
}

/// One JSON file of the ZIP (written indented).
#[derive(Debug, Clone, PartialEq)]
pub struct ExportFile {
    pub name: String,
    pub value: Value,
}

impl ExportFile {
    pub fn json(name: impl Into<String>, value: Value) -> Self {
        Self {
            name: name.into(),
            value,
        }
    }
}

/// A sign-in method of the member (`account.json` `signInMethods`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportIdentity {
    pub provider: String,
    pub email: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// A document the member accepted (`consents.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportConsent {
    pub document: String,
    pub version: String,
    pub accepted_at: DateTime<Utc>,
    pub platform: Option<String>,
    pub app_version: Option<String>,
}

/// The `data_exports` table, plus the member's identities and consents the archive lists.
#[async_trait]
pub trait DataExportRepository: Send + Sync {
    /// The newest request.
    async fn latest_export(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<DataExport>, DbError>;

    /// The newest request that did not fail (for the request cooldown).
    async fn latest_counted_export(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<DataExport>, DbError>;

    async fn create_export(
        &self,
        conn: Conn<'_>,
        id: &str,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;

    /// The row, or `None` (a malformed id is no row).
    async fn find_export(&self, conn: Conn<'_>, id: &str) -> Result<Option<DataExport>, DbError>;

    #[allow(clippy::too_many_arguments)]
    async fn mark_export_ready(
        &self,
        conn: Conn<'_>,
        id: &str,
        ready_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
        key: &str,
        bucket: &str,
        size: i32,
    ) -> Result<(), DbError>;

    /// FAILED, only while PENDING.
    async fn mark_export_failed(&self, conn: Conn<'_>, id: &str) -> Result<(), DbError>;

    /// READY exports whose `expires_at` is not after `now`.
    async fn due_exports(
        &self,
        conn: Conn<'_>,
        now: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<DataExport>, DbError>;

    /// EXPIRED, with the storage key and bucket cleared.
    async fn mark_export_expired(&self, conn: Conn<'_>, id: &str) -> Result<(), DbError>;

    async fn identities_of(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<ExportIdentity>, DbError>;

    async fn consents_of(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<ExportConsent>, DbError>;
}

/// 400 `EXPORT_RATE_LIMITED` with `retryAt` (RFC 3339, UTC).
pub(super) fn export_rate_limited(retry_at: DateTime<Utc>) -> AppError {
    AppError::bad_request(codes::EXPORT_RATE_LIMITED, "one export per 24 hours").with_extra(
        "retryAt",
        retry_at.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
    )
}

/// 400 `EXPORT_NOT_READY`.
pub(super) fn export_not_ready() -> AppError {
    AppError::bad_request(codes::EXPORT_NOT_READY, "export not ready")
}

/// 400 `EXPORT_EXPIRED`.
pub(super) fn export_expired() -> AppError {
    AppError::bad_request(codes::EXPORT_EXPIRED, "export expired")
}
