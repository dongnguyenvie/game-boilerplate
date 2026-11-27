use rb_kernel_core::AppError;
use rb_kernel_core::validate::normalize_email;
use serde_json::json;

use super::UseCases;
use super::shared::Audit;
use crate::domain::{
    ACTION_SIGN_IN_FAILED, Caller, ChallengePurpose, FailureStep, SignInResult, invalid_credentials,
};

impl UseCases {
    /// Staff sign-in step 1: checks the password and returns the challenge for the TOTP step, or
    /// for enrolment on the first sign-in. An unknown, disabled or wrong account all
    /// answer `INVALID_CREDENTIALS` after the same work (no account probing).
    pub async fn admin_sign_in(
        &self,
        caller: &Caller,
        email: &str,
        password: &str,
    ) -> Result<SignInResult, AppError> {
        let email = normalize_email(email);
        let admin = self.repo.account_by_email(self.db.conn(), &email).await?;
        let admin = match admin {
            Some(a) if a.active() => a,
            other => {
                let dummy = self.dummy_hash().await?;
                self.verify_password(password, &dummy).await?;
                let (entity_id, reason) = match &other {
                    Some(a) => (Some(a.id.clone()), "disabled"),
                    None => (None, "unknown_account"),
                };
                let _ = self
                    .record_audit(
                        caller,
                        Audit {
                            action: ACTION_SIGN_IN_FAILED,
                            actor_id: None,
                            entity_id,
                            after_state: Some(json!({ "reason": reason })),
                        },
                    )
                    .await;
                return Err(invalid_credentials());
            }
        };
        self.assert_not_locked(&admin)?;
        if !self.verify_password(password, &admin.password_hash).await? {
            return Err(self
                .register_failure(caller, &admin, FailureStep::Password)
                .await);
        }
        let purpose = if admin.totp_enrolled() {
            ChallengePurpose::Verify
        } else {
            ChallengePurpose::Enrol
        };
        let challenge_id = self.sign_challenge(&admin.id, purpose)?;
        Ok(SignInResult {
            totp_setup_required: purpose == ChallengePurpose::Enrol,
            must_change_password: admin.must_change_password,
            challenge_id,
        })
    }
}
