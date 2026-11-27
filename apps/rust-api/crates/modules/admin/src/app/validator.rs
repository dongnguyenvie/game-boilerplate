//! The staff token check: the token proves who and which session; the account (still active,
//! authenticator enrolled) and the session (not revoked or expired) are read live, so a disabled
//! admin or a role change applies on the next request. Bound into `Guards` by `AdminModule::with_sources`,
//! so `AdminAuth` of every module runs it.

use std::sync::Arc;

use rb_infra_security::AUDIENCE_ADMIN;
use rb_kernel_core::AppError;
use rb_kernel_http::{AdminPrincipal, AdminValidator, ValidateFuture};

use super::UseCases;
use crate::domain::{StaffToken, invalid_token, password_change_required, session_revoked};

/// The [`AdminValidator`] of the admin module: refuses an account on a temporary password.
pub struct AdminTokenValidator {
    cases: Arc<UseCases>,
}

impl AdminTokenValidator {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }
}

impl AdminValidator for AdminTokenValidator {
    fn validate_admin_token<'a>(&'a self, token: &'a str) -> ValidateFuture<'a, AdminPrincipal> {
        Box::pin(async move {
            let t = self.cases.validate_admin_token(token, false).await?;
            Ok(AdminPrincipal {
                admin_id: t.admin_id,
                session_id: t.session_id,
                role: t.role,
            })
        })
    }
}

impl UseCases {
    /// The staff account of an access token. `allow_temporary` lets an account on a temporary
    /// password through: only me, sign-out and change-password pass it.
    pub async fn validate_admin_token(
        &self,
        token: &str,
        allow_temporary: bool,
    ) -> Result<StaffToken, AppError> {
        let claims = match self.tokens.parse(token, AUDIENCE_ADMIN) {
            Ok(c) if !c.subject.is_empty() && !c.session_id.is_empty() => c,
            _ => return Err(invalid_token()),
        };
        let now = self.clock.now();
        let live = self
            .repo
            .session_live(self.db.conn(), &claims.session_id, &claims.subject, now)
            .await?;
        let admin = if live {
            self.repo.account(self.db.conn(), &claims.subject).await?
        } else {
            None
        };
        let admin = match admin {
            Some(a) if a.active() && a.totp_enabled_at.is_some() => a,
            _ => return Err(session_revoked()),
        };
        if admin.must_change_password && !allow_temporary {
            return Err(password_change_required());
        }
        Ok(StaffToken {
            admin_id: admin.id,
            session_id: claims.session_id,
            role: admin.role,
        })
    }
}
