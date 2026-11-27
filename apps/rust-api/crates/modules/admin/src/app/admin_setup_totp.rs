use rb_kernel_core::AppError;

use super::UseCases;
use crate::domain::{
    ChallengePurpose, TOTP_ISSUER, TotpSetup, new_totp_secret, otpauth_uri, totp_already_enrolled,
};

impl UseCases {
    /// First sign-in: a new authenticator secret, stored encrypted as pending, and its otpauth URI.
    pub async fn admin_setup_totp(&self, challenge_id: &str) -> Result<TotpSetup, AppError> {
        let admin = self
            .admin_for_challenge(challenge_id, ChallengePurpose::Enrol)
            .await?;
        if admin.totp_enabled_at.is_some() {
            return Err(totp_already_enrolled());
        }
        let secret = new_totp_secret();
        let uri = otpauth_uri(TOTP_ISSUER, &admin.email, &secret);
        let enc = self.cipher.encrypt(&secret).map_err(AppError::internal)?;
        self.repo
            .save_pending_totp(self.db.conn(), &admin.id, &enc, self.clock.now())
            .await?;
        Ok(TotpSetup {
            otpauth_uri: uri,
            secret,
        })
    }
}
