//! The use cases of the admin module, one per file. [`UseCases`]
//! holds what they share; the sign-in steps share the helpers in `shared.rs`; the storage they
//! need is the [`Repository`] trait, so a use case never sees sqlx.

mod admin_change_password;
mod admin_confirm_totp;
mod admin_me;
mod admin_refresh;
mod admin_setup_totp;
mod admin_sign_in;
mod admin_sign_out;
mod admin_user;
mod admin_users;
mod admin_verify_totp;
mod audit;
mod compute_metrics;
mod create_account;
mod disable_account;
mod enable_account;
mod get_user_detail;
mod initial_backfill;
mod invite_mail;
mod list_accounts;
mod list_audit_log;
mod metrics;
mod metrics_backfill;
mod metrics_daily;
#[cfg(test)]
mod metrics_tests;
mod moderation_reads;
mod notifications_reads;
mod report_metrics;
mod reset_totp;
mod search_users;
mod set_account_role;
mod shared;
mod validator;

pub use admin_change_password::AdminChangePasswordInput;
pub use admin_confirm_totp::AdminConfirmTotpInput;
pub use admin_verify_totp::AdminVerifyTotpInput;
pub use audit::{
    ACTION_CREATE, ACTION_DISABLE, ACTION_ENABLE, ACTION_ROLE_SET, ACTION_TOTP_RESET,
    AuditProvider, AuditRecorder,
};
pub use create_account::Invitation;
pub use get_user_detail::UserDetail;
pub use list_accounts::StaffRepository;
pub use list_audit_log::{AuditFilter, AuditLogRepository, AuditRow};
pub use metrics::{
    MetricDay, MetricSource, MetricValue, Metrics, MetricsComponents, MetricsQuery, MetricsReport,
    MetricsRepository, StoredMetric,
};
pub use moderation_reads::{ModerationReadsProvider, StaffReads};
pub use notifications_reads::NotificationsReadsProvider;
pub use search_users::{Consumers, DetailSection, UserDirectory, UserListItem, UserSearch};
pub use shared::RateKey;
pub use validator::AdminTokenValidator;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_infra_audit::AuditWriter;
use rb_infra_mailer::TemplatedMailer;
use rb_infra_ratelimit::Limiter;
use rb_infra_security::{Cipher, PasswordHashing, TokenProvider};
use rb_kernel_core::Clock;
use rb_kernel_db::{Conn, Db, DbError};
use rb_kernel_http::{GuardState, Guards};

use crate::domain::{Account, NewSession, Session};

/// The storage of `admin_accounts`, `admin_sessions` and `admin_recovery_codes`. A malformed id
/// finds nothing. The methods that write several rows run them on the one connection they are
/// given, so the caller passes a transaction.
#[async_trait]
pub trait Repository: StaffReads + Send + Sync {
    async fn account(&self, conn: Conn<'_>, id: &str) -> Result<Option<Account>, DbError>;
    async fn account_by_email(
        &self,
        conn: Conn<'_>,
        email: &str,
    ) -> Result<Option<Account>, DbError>;
    /// Counts a failure in the window that starts after `floor`; the new count, `None` when the
    /// account is gone.
    async fn count_failure(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
        floor: DateTime<Utc>,
    ) -> Result<Option<i32>, DbError>;
    async fn lock(
        &self,
        conn: Conn<'_>,
        id: &str,
        until: DateTime<Utc>,
        at: DateTime<Utc>,
    ) -> Result<(), DbError>;
    /// Claims a TOTP step once; false when it (or a later one) was already used.
    async fn claim_totp_step(&self, conn: Conn<'_>, id: &str, step: i64) -> Result<bool, DbError>;
    /// Spends an unused recovery code; false when none matches.
    async fn use_recovery_code(
        &self,
        conn: Conn<'_>,
        admin_id: &str,
        code_hash: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, DbError>;
    async fn save_pending_totp(
        &self,
        conn: Conn<'_>,
        id: &str,
        secret_enc: &str,
        at: DateTime<Utc>,
    ) -> Result<(), DbError>;
    /// Replaces the recovery codes, activates the pending secret and reloads the account.
    async fn enable_totp(
        &self,
        conn: Conn<'_>,
        id: &str,
        secret_enc: &str,
        code_hashes: &[String],
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError>;
    /// Resets the failure counters, stamps the sign-in and inserts the session.
    async fn create_session(&self, conn: Conn<'_>, s: &NewSession) -> Result<(), DbError>;
    /// The session whose current or previous refresh hash is `hash`.
    async fn session_by_refresh_hash(
        &self,
        conn: Conn<'_>,
        hash: &str,
    ) -> Result<Option<Session>, DbError>;
    /// Swaps `old_hash` for `new_hash` while the session is unrevoked; false if it moved.
    #[allow(clippy::too_many_arguments)]
    async fn rotate_session(
        &self,
        conn: Conn<'_>,
        id: &str,
        old_hash: &str,
        new_hash: &str,
        at: DateTime<Utc>,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<bool, DbError>;
    async fn revoke_session(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<(), DbError>;
    /// Whether the session is unrevoked, unexpired and belongs to `admin_id`.
    async fn session_live(
        &self,
        conn: Conn<'_>,
        session_id: &str,
        admin_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError>;
    /// Sets the password, clears `must_change_password` and revokes every other session.
    async fn change_password(
        &self,
        conn: Conn<'_>,
        admin_id: &str,
        keep_session_id: &str,
        hash: &str,
        at: DateTime<Utc>,
    ) -> Result<(), DbError>;
}

/// What the use cases are built on.
pub struct Components {
    pub repo: Arc<dyn Repository>,
    /// The account changes (`StaffRepository`) and the audit log reads.
    pub staff: Arc<dyn StaffRepository>,
    pub audit_log: Arc<dyn AuditLogRepository>,
    pub mail: Arc<TemplatedMailer>,
    /// `PUBLIC_WEB_URL`: the sign-in link of the invitation mail.
    pub web_url: String,
    pub db: Db,
    pub clock: Arc<dyn Clock>,
    pub tokens: Arc<dyn TokenProvider>,
    pub hasher: Arc<dyn PasswordHashing>,
    pub cipher: Arc<dyn Cipher>,
    pub audit: Arc<dyn AuditWriter>,
    pub limiter: Arc<dyn Limiter>,
    pub guards: Arc<Guards>,
    /// What the member search and detail read of other modules.
    pub consumers: Consumers,
}

/// The use cases of the module on their shared components.
pub struct UseCases {
    repo: Arc<dyn Repository>,
    staff: Arc<dyn StaffRepository>,
    audit_log: Arc<dyn AuditLogRepository>,
    mail: Arc<TemplatedMailer>,
    web_url: String,
    recorder: Arc<AuditRecorder>,
    db: Db,
    clock: Arc<dyn Clock>,
    tokens: Arc<dyn TokenProvider>,
    hasher: Arc<dyn PasswordHashing>,
    cipher: Arc<dyn Cipher>,
    audit: Arc<dyn AuditWriter>,
    limiter: Arc<dyn Limiter>,
    guards: Arc<Guards>,
    consumers: Consumers,
    /// The hash a missing account is verified against, made once.
    dummy_hash: tokio::sync::OnceCell<String>,
}

impl UseCases {
    /// Binds the use cases to their components.
    pub fn new(c: Components) -> Self {
        let recorder = Arc::new(AuditRecorder::new(c.audit.clone(), c.clock.clone()));
        Self {
            repo: c.repo,
            staff: c.staff,
            audit_log: c.audit_log,
            mail: c.mail,
            web_url: c.web_url,
            recorder,
            db: c.db,
            clock: c.clock,
            tokens: c.tokens,
            hasher: c.hasher,
            cipher: c.cipher,
            audit: c.audit,
            limiter: c.limiter,
            guards: c.guards,
            consumers: c.consumers,
            dummy_hash: tokio::sync::OnceCell::new(),
        }
    }
}

impl GuardState for UseCases {
    fn guards(&self) -> &Guards {
        &self.guards
    }
}
