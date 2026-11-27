use rb_kernel_core::AppError;

use super::UseCases;
use crate::domain::{Caller, ChallengePurpose, FailureStep, IssuedSession, recovery_hash};

/// What `adminVerifyTotp` takes.
#[derive(Debug, Clone, PartialEq)]
pub struct AdminVerifyTotpInput {
    pub challenge_id: String,
    pub code: String,
}

impl UseCases {
    /// Staff sign-in step 2: an authenticator code (each step accepted once) or an unused recovery
    /// code opens the session.
    pub async fn admin_verify_totp(
        &self,
        caller: &Caller,
        input: AdminVerifyTotpInput,
    ) -> Result<IssuedSession, AppError> {
        let admin = self
            .admin_for_challenge(&input.challenge_id, ChallengePurpose::Verify)
            .await?;
        self.assert_not_locked(&admin)?;
        let mut ok = false;
        if let Some(enc) = admin.totp_secret_enc.as_deref() {
            ok = self.claim_code(&admin.id, enc, &input.code).await?;
        }
        if !ok {
            ok = self
                .repo
                .use_recovery_code(
                    self.db.conn(),
                    &admin.id,
                    &recovery_hash(&input.code),
                    self.clock.now(),
                )
                .await?;
        }
        if !ok {
            return Err(self
                .register_failure(caller, &admin, FailureStep::Totp)
                .await);
        }
        self.start_session(caller, &admin, Vec::new()).await
    }
}
