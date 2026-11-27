//! `rb_mod_auth` consumes the members of the users module.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rb_kernel_core::AppError;
use rb_kernel_db::Conn;
use rb_kernel_platform::Deps;
use rb_mod_auth::{AuthMember, CreateAuthMemberError, Members};
use rb_mod_users::{AuthMembersProvider, UsersModule};

/// The users `AuthMembersProvider` as the auth module's [`Members`].
pub struct AuthUsers {
    members: Arc<AuthMembersProvider>,
}

impl AuthUsers {
    /// Builds the provider on its own users module: the constructors only wire structs.
    pub fn new(deps: &Deps) -> Self {
        let users = UsersModule::new(deps, crate::modules::users_consumers(deps));
        Self {
            members: users.auth_members(),
        }
    }
}

#[async_trait]
impl Members for AuthUsers {
    async fn find(&self, conn: Conn<'_>, id: &str) -> Result<Option<AuthMember>, AppError> {
        self.members.find(conn, id).await
    }

    async fn create(&self, conn: Conn<'_>, m: &AuthMember) -> Result<(), CreateAuthMemberError> {
        self.members.create(conn, m).await
    }

    async fn set_name(&self, conn: Conn<'_>, id: &str, name: &str) -> Result<(), AppError> {
        self.members.set_name(conn, id, name).await
    }

    async fn touch_last_active(
        &self,
        conn: Conn<'_>,
        id: &str,
        throttle: Duration,
    ) -> Result<(), AppError> {
        self.members.touch_last_active(conn, id, throttle).await
    }
}
