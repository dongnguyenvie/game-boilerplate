//! What the use cases need from storage. The trait speaks `rb_kernel_db::Conn` (the pool or the
//! open transaction) and `DbError`, never a sqlx type, so it stays object safe and testable with
//! a fake.

use async_trait::async_trait;
use rb_kernel_core::AppError;
use rb_kernel_core::enums::{LegalDocumentType, Locale};
use rb_kernel_db::{Conn, DbError, Tx};
use rb_mod_admin_port::StaffAction;

use crate::domain::{LegalDocument, Settings, SettingsChanges};

#[async_trait]
pub trait Repository: Send + Sync {
    /// Reads the settings row, creating it with defaults on first read.
    async fn get_or_create_config(&self, conn: Conn<'_>) -> Result<Settings, DbError>;

    /// The most recently published document of a type and locale.
    async fn latest_legal(
        &self,
        conn: Conn<'_>,
        doc_type: LegalDocumentType,
        locale: Locale,
    ) -> Result<Option<LegalDocument>, DbError>;

    /// Applies the changes to the settings row (created first when missing), stamps `updated_at`
    /// and `updated_by_id`, and returns the row.
    async fn save_config(
        &self,
        conn: Conn<'_>,
        changes: &SettingsChanges,
        actor_id: &str,
    ) -> Result<Settings, DbError>;

    /// Inserts a document published by `actor_id`; a duplicate (type, locale, version) is a unique
    /// constraint [`DbError`].
    async fn create_legal(
        &self,
        conn: Conn<'_>,
        doc: &LegalDocument,
        actor_id: &str,
    ) -> Result<(), DbError>;
}

/// What the staff operations ask of the admin side: the audit row of a staff action, written in
/// the caller's transaction (the adapter forwards to the admin `AuditProvider`).
#[async_trait]
pub trait Audit: Send + Sync {
    async fn record(&self, tx: &mut Tx<'_>, action: StaffAction) -> Result<(), AppError>;
}
