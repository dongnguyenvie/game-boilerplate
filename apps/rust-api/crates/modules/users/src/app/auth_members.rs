//! The provider the auth module reads and writes the `users` table through. It answers in
//! the DTOs of `rb_mod_users_port`; `rb_app` adapts it to the trait auth declares
//! (`adapters/auth_users.rs`). Every method takes the [`Conn`] to run on, so a call joins the
//! transaction of the caller.

use std::sync::Arc;
use std::time::Duration;

use rb_kernel_core::AppError;
use rb_kernel_db::{Conn, ConstraintKind};
use rb_mod_users_port::{AuthMember, CreateAuthMemberError};

use super::UseCases;
use crate::domain::User;

/// Find, create, set name and touch last active of a member, for sign-in.
pub struct AuthMembersProvider {
    cases: Arc<UseCases>,
}

fn to_dto(u: User) -> AuthMember {
    AuthMember {
        id: u.id,
        email: u.email,
        phone: u.phone,
        name: u.name,
        status: u.status,
        suspended_until: u.suspended_until,
        deleted_at: u.deleted_at,
        purge_after: u.purge_after,
        purged_at: u.purged_at,
        onboarding_completed_at: u.onboarding_completed_at,
        created_at: u.created_at,
        updated_at: u.updated_at,
    }
}

impl AuthMembersProvider {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }

    /// The member, or `None`.
    pub async fn find(&self, conn: Conn<'_>, id: &str) -> Result<Option<AuthMember>, AppError> {
        Ok(self.cases.repo.find_user(conn, id).await?.map(to_dto))
    }

    /// Inserts the member with status and name as given; a taken email or phone is
    /// [`CreateAuthMemberError::Conflict`].
    pub async fn create(
        &self,
        conn: Conn<'_>,
        m: &AuthMember,
    ) -> Result<(), CreateAuthMemberError> {
        match self.cases.repo.create_auth_member(conn, m).await {
            Ok(()) => Ok(()),
            Err(e) if e.constraint_kind() == Some(ConstraintKind::Unique) => {
                Err(CreateAuthMemberError::Conflict)
            }
            Err(e) => Err(CreateAuthMemberError::Other(e.into())),
        }
    }

    /// Sets the display name.
    pub async fn set_name(&self, conn: Conn<'_>, id: &str, name: &str) -> Result<(), AppError> {
        let now = self.cases.clock.now();
        Ok(self
            .cases
            .repo
            .set_auth_member_name(conn, id, name, now)
            .await?)
    }

    /// Stamps `last_active_at` unless it was stamped within the throttle already, so
    /// replicas without a shared cache still write at most once per window.
    pub async fn touch_last_active(
        &self,
        conn: Conn<'_>,
        id: &str,
        throttle: Duration,
    ) -> Result<(), AppError> {
        let now = self.cases.clock.now();
        Ok(self
            .cases
            .repo
            .touch_last_active(conn, id, now, throttle)
            .await?)
    }
}
