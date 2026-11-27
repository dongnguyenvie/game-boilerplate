//! `rb_mod_users_port`: what other modules may use of the users module: DTOs, event topics and
//! payloads. A consumer never depends on `rb_mod_users`; it declares the trait it needs
//! in its own crate and `rb_app` adapts the provider of `rb_mod_users` to it in
//! `adapters/<consumer>_users.rs`.

use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use serde::{Deserialize, Serialize};

pub mod chats;
pub mod notifications;
pub mod safety;
pub mod subscriptions;
pub mod support;

/// Topic `users.onboarded`: onboarding finished, the member is now ACTIVE.
pub const ONBOARDED: &str = "users.onboarded";

/// The payload of `users.onboarded`: ids, not entities. Delivery is at least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Onboarded {
    pub user_id: String,
}

/// The users row as sign-in reads and creates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthMember {
    pub id: String,
    pub email: String,
    pub phone: Option<String>,
    pub name: Option<String>,
    pub status: String,
    pub suspended_until: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub purge_after: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
    pub onboarding_completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Why `AuthMembersProvider::create` failed.
#[derive(Debug)]
pub enum CreateAuthMemberError {
    /// The email or phone is taken (a unique violation: two first sign-ins raced).
    Conflict,
    /// Any other failure.
    Other(AppError),
}

impl From<CreateAuthMemberError> for AppError {
    fn from(e: CreateAuthMemberError) -> Self {
        match e {
            CreateAuthMemberError::Conflict => AppError::internal("users: unique violation"),
            CreateAuthMemberError::Other(e) => e,
        }
    }
}

/// Topic `users.deleted`: the member deleted their account; the sessions end and the
/// purge is scheduled.
pub const DELETED: &str = "users.deleted";

/// The payload of `users.deleted`: ids, not entities. Delivery is at least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deleted {
    pub user_id: String,
}

/// Topic `users.restored`: a deleted account was restored within the 30 days.
pub const RESTORED: &str = "users.restored";

/// The payload of `users.restored`: ids, not entities. Delivery is at least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Restored {
    pub user_id: String,
}

/// Topic `users.purged`: the purge removed the member's data; modules owning member data
/// listen and delete or anonymise their rows.
pub const PURGED: &str = "users.purged";

/// The payload of `users.purged`: ids, not entities. Delivery is at least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Purged {
    pub user_id: String,
}
