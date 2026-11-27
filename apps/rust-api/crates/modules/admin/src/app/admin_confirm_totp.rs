use rb_kernel_core::AppError;

use super::UseCases;
use super::shared::Audit;
use crate::domain::{
    ACTION_TOTP_ENROLLED, Caller, ChallengePurpose, FailureStep, IssuedSession,
    RECOVERY_CODE_COUNT, challenge_expired, new_recovery_code, recovery_hash,
    totp_already_enrolled,
};

/// What `adminConfirmTotp` takes.
#[derive(Debug, Clone, PartialEq)]
pub struct AdminConfirmTotpInput {
    pub challenge_id: String,
    pub code: String,
}

impl UseCases {
    /// First sign-in: confirms the authenticator with a code of the pending secret, makes the
    /// recovery codes (shown once) and opens the session.
    pub async fn admin_confirm_totp(
        &self,
        caller: &Caller,
        input: AdminConfirmTotpInput,
    ) -> Result<IssuedSession, AppError> {
        let admin = self
            .admin_for_challenge(&input.challenge_id, ChallengePurpose::Enrol)
            .await?;
        self.assert_not_locked(&admin)?;
        if admin.totp_enabled_at.is_some() {
            return Err(totp_already_enrolled());
        }
        let Some(pending) = admin.totp_pending_enc.clone() else {
            return Err(challenge_expired());
        };
        if !self.claim_code(&admin.id, &pending, &input.code).await? {
            return Err(self
                .register_failure(caller, &admin, FailureStep::Totp)
                .await);
        }
        let codes: Vec<String> = (0..RECOVERY_CODE_COUNT)
            .map(|_| new_recovery_code())
            .collect();
        let hashes: Vec<String> = codes.iter().map(|c| recovery_hash(c)).collect();
        let now = self.clock.now();
        let mut tx = self.db.begin().await?;
        let updated = match self
            .repo
            .enable_totp(tx.conn(), &admin.id, &pending, &hashes, now)
            .await
        {
            Ok(Some(a)) => a,
            Ok(None) => {
                let _ = tx.rollback().await;
                return Err(AppError::internal(
                    "admin: account vanished while enrolling",
                ));
            }
            Err(e) => {
                let _ = tx.rollback().await;
                return Err(e.into());
            }
        };
        tx.commit().await?;
        let _ = self
            .record_audit(
                caller,
                Audit {
                    action: ACTION_TOTP_ENROLLED,
                    actor_id: Some(admin.id.clone()),
                    entity_id: Some(admin.id.clone()),
                    after_state: None,
                },
            )
            .await;
        self.start_session(caller, &updated, codes).await
    }
}
