//! What the use cases need from storage and from other modules. The repository speaks
//! `rb_kernel_db::Conn` (the pool or the open transaction) and `DbError`, never a sqlx type, so it
//! stays object safe and testable with a fake. The consumer traits are what the users module needs
//! from the auth module; `rb_app` adapts the provider to them in `adapters/users_auth.rs`.

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_db::{Conn, DbError};
use rb_mod_users_port::AuthMember;
use rb_mod_users_port::notifications::{MailAudienceMember, MailAudienceQuery, MailMember};

use super::Accounts;
use crate::domain::User;

/// The keyset of the member directory: the JSON inside the cursor (field
/// names `At` and `ID`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DirectoryCursor {
    #[serde(rename = "At", default)]
    pub at: Option<DateTime<Utc>>,
    #[serde(rename = "ID", default)]
    pub id: String,
}

/// One page read of the directory: ACTIVE members except `viewer_id`, whose first name contains
/// `query`, newest first after `after`.
#[derive(Debug, Clone)]
pub struct DirectoryQuery {
    pub viewer_id: String,
    pub query: String,
    pub after: Option<(DateTime<Utc>, String)>,
    pub limit: i64,
}

/// The member search of the console; empty fields do not filter.
#[derive(Debug, Clone, Default)]
pub struct AdminUserQuery {
    /// An exact contact address.
    pub email: Option<String>,
    /// Limits to these ids (search by member or report id).
    pub ids: Option<Vec<String>>,
    /// Case-insensitive first name prefix, OR the member is one of `or_ids`.
    pub first_name_prefix: String,
    pub or_ids: Vec<String>,
    /// A `MemberStatus` string; `DELETED` also matches a set `deleted_at`.
    pub status: Option<String>,
    pub after_id: Option<String>,
    pub limit: i64,
}

/// The `users` table.
#[async_trait]
pub trait Repository: Send + Sync {
    /// The row, or `None` (a malformed id is no row).
    async fn find_user(&self, conn: Conn<'_>, id: &str) -> Result<Option<User>, DbError>;

    /// The users among `ids`, one query; an invalid id is no row.
    async fn find_users(&self, conn: Conn<'_>, ids: &[String]) -> Result<Vec<User>, DbError>;

    /// The mail fields of the users among `ids`, one query; an invalid id is no row.
    async fn mail_members(
        &self,
        conn: Conn<'_>,
        ids: &[String],
    ) -> Result<Vec<MailMember>, DbError>;

    /// The id of the user with this address, ignoring case.
    async fn mail_member_id_by_email(
        &self,
        conn: Conn<'_>,
        email: &str,
    ) -> Result<Option<String>, DbError>;

    /// The members passing the user-side part of the campaign audience for `q`, with an id above `after_id` (empty:
    /// no bound), in id order.
    async fn mail_audience(
        &self,
        conn: Conn<'_>,
        q: &MailAudienceQuery,
        after_id: &str,
        limit: i64,
    ) -> Result<Vec<MailAudienceMember>, DbError>;

    /// Sets `first_name` and `updated_at`.
    async fn set_first_name(
        &self,
        conn: Conn<'_>,
        id: &str,
        first_name: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;

    /// Another member's row holds this address.
    async fn email_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
    ) -> Result<bool, DbError>;

    /// Sets `email` and `updated_at`; a unique violation is a `DbError` of kind `Unique`.
    async fn set_email(
        &self,
        conn: Conn<'_>,
        id: &str,
        email: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;

    /// Sets `phone` and `updated_at`; a unique violation is a `DbError` of kind `Unique`.
    async fn set_phone(
        &self,
        conn: Conn<'_>,
        id: &str,
        phone: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;

    /// Unlink keeps the row in line with the identities: sets `email` when
    /// given, clears `phone` when asked, and stamps `updated_at`.
    async fn set_contact_after_unlink(
        &self,
        conn: Conn<'_>,
        id: &str,
        email: Option<&str>,
        clear_phone: bool,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;

    /// Sets `locale` and `updated_at`.
    async fn set_locale(
        &self,
        conn: Conn<'_>,
        id: &str,
        locale: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;

    /// Sets ACTIVE while still ONBOARDING and not completed; false otherwise.
    async fn complete_onboarding(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError>;

    /// The members of the query, `created_at` then `id` descending.
    async fn list_directory(
        &self,
        conn: Conn<'_>,
        q: &DirectoryQuery,
    ) -> Result<Vec<User>, DbError>;

    /// One batch of the console member search, newest id first.
    async fn search_users(&self, conn: Conn<'_>, q: &AdminUserQuery) -> Result<Vec<User>, DbError>;

    /// Inserts only the columns sign-in sets; the others keep their database defaults.
    async fn create_auth_member(&self, conn: Conn<'_>, m: &AuthMember) -> Result<(), DbError>;

    /// Sets `name` and `updated_at`.
    async fn set_auth_member_name(
        &self,
        conn: Conn<'_>,
        id: &str,
        name: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;

    /// Stamps `last_active_at` unless it was stamped within `throttle` of `now` already.
    async fn touch_last_active(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
        throttle: Duration,
    ) -> Result<(), DbError>;

    /// Sets DELETED keeping the previous status, so a suspension or ban survives a restore; false
    /// when the member is missing or already deleted.
    async fn mark_deleted(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
        purge_after: DateTime<Utc>,
        reason: Option<&str>,
    ) -> Result<bool, DbError>;

    /// Sets `status` back on a deleted, not purged account; false when it is not.
    async fn restore(
        &self,
        conn: Conn<'_>,
        id: &str,
        status: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError>;

    /// Deleted, not purged accounts whose `purge_after` is before `before`, oldest first, as
    /// `(id, purge_after)`.
    async fn overdue_purges(
        &self,
        conn: Conn<'_>,
        before: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<(String, DateTime<Utc>)>, DbError>;

    /// The storage keys of the member's data export files.
    async fn export_storage_keys(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<String>, DbError>;

    /// Deletes the data export rows and turns the row into the anonymised tombstone.
    async fn purge_user(&self, conn: Conn<'_>, id: &str, now: DateTime<Utc>)
    -> Result<(), DbError>;
}

/// The current-consent check: a member without it is refused with `CONSENT_REQUIRED` and
/// cannot finish onboarding. Provided by the auth module.
#[async_trait]
pub trait ConsentCheck: Send + Sync {
    async fn has_current_consent(&self, user_id: &str) -> Result<bool, AppError>;
}

/// The providers the users module consumes, bound at boot by `rb_app::modules::users`.
#[derive(Clone)]
pub struct Consumers {
    pub accounts: std::sync::Arc<dyn Accounts>,
    pub consent: std::sync::Arc<dyn ConsentCheck>,
}
