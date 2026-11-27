//! What the member search and detail read of other modules: the consumer traits `rb_app`
//! adapts in `adapters/admin_users.rs`, and the staff permission check the two operations share.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::enums::{MemberStatus, PermissionKey};
use rb_kernel_core::{AppError, Page, PageInput};
use rb_kernel_http::AdminPrincipal;
use rb_mod_admin_port::require_permissions;
use serde_json::Value;

use super::UseCases;
use super::shared::Audit;
use crate::domain::Caller;

/// The filter of `adminUsers`.
#[derive(Debug, Clone, Default)]
pub struct UserSearch {
    pub query: String,
    pub status: Option<MemberStatus>,
    /// `user:read_private`: the email is shown whole and searchable.
    pub can_see_private: bool,
    pub page: PageInput,
}

/// One row of the member search.
#[derive(Debug, Clone, PartialEq)]
pub struct UserListItem {
    pub id: String,
    /// Masked without `user:read_private`; `None` for a deleted account.
    pub email: Option<String>,
    pub first_name: Option<String>,
    pub status: MemberStatus,
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
}

/// The member data the console searches, provided by the users module.
#[async_trait]
pub trait UserDirectory: Send + Sync {
    async fn search(&self, q: UserSearch) -> Result<Page<UserListItem>, AppError>;
    /// Whether the member exists.
    async fn exists(&self, user_id: &str) -> Result<bool, AppError>;
}

/// One block of a member's detail page (account, member, sessions), provided by the module that
/// owns the data.
#[async_trait]
pub trait DetailSection: Send + Sync {
    /// The key of the section in the response.
    fn name(&self) -> &'static str;
    /// The section as the wire carries it.
    async fn load(&self, user_id: &str, can_see_private: bool) -> Result<Value, AppError>;
}

/// The providers the member search and detail consume.
#[derive(Clone)]
pub struct Consumers {
    pub users: Arc<dyn UserDirectory>,
    pub sections: Vec<Arc<dyn DetailSection>>,
}

impl UseCases {
    /// Refuses with 403 `PERMISSION_REQUIRED` unless the role grants `perm`, and audits the refusal
    /// as `permission_denied`.
    pub async fn permit(
        &self,
        caller: &Caller,
        admin: &AdminPrincipal,
        operation: &str,
        perm: PermissionKey,
    ) -> Result<(), AppError> {
        let Err(denied) = require_permissions(&admin.role, operation, &[perm]) else {
            return Ok(());
        };
        let _ = self
            .record_audit(
                caller,
                Audit {
                    action: rb_mod_admin_port::ACTION_PERMISSION_DENIED,
                    actor_id: Some(admin.admin_id.clone()),
                    entity_id: Some(admin.admin_id.clone()),
                    after_state: Some(denied.after_state()),
                },
            )
            .await;
        Err(denied.error())
    }

    /// Whether the role reads private member data.
    pub(super) fn can_see_private(admin: &AdminPrincipal) -> bool {
        rb_mod_admin_port::grants(&admin.role, PermissionKey::UserReadPrivate)
    }
}
