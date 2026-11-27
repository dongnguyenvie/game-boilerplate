//! TEMPORARY (`AUTH_EMAIL_BYPASS`): signs in by email alone, no code and no mail. Anyone can sign
//! in as any address while it is on; remove it before real users (docs/decisions.md).

use rb_kernel_core::enums::AuthProvider;
use rb_kernel_core::{AppError, validate};
use rb_mod_auth_port::AuthPayload;

use super::UseCases;
use super::sign_in::{SignInContext, VerifiedSignIn};
use crate::domain::invalid_email;

impl UseCases {
    /// Whether `AUTH_EMAIL_BYPASS` is on.
    pub fn email_bypass_enabled(&self) -> bool {
        self.settings.email_bypass
    }

    /// Finds or creates the member of the address exactly like a verified email code would
    /// (`verify_email_otp`); a sign-up without a consent pair takes the current one.
    pub async fn sign_in_with_email_bypass(
        &self,
        raw_email: &str,
        mut sc: SignInContext,
    ) -> Result<AuthPayload, AppError> {
        if !self.settings.email_bypass {
            return Err(AppError::not_found("not found"));
        }
        let email = validate::normalize_email(raw_email);
        if !validate::email(&email) {
            return Err(invalid_email());
        }
        if sc.consent.is_none() {
            sc.consent = Some(self.consents.current().await?);
        }
        let v = VerifiedSignIn {
            provider: AuthProvider::Email,
            subject: email.clone(),
            email: Some(email),
            email_verified: true,
            name: None,
        };
        self.sign_in(&v, &sc).await
    }
}
