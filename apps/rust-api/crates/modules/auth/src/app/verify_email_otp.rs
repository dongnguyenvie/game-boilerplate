use rb_kernel_core::AppError;
use rb_kernel_core::enums::AuthProvider;
use rb_mod_auth_port::AuthPayload;

use super::UseCases;
use super::otp::OtpKind;
use super::sign_in::{SignInContext, VerifiedSignIn};

impl UseCases {
    /// The verified email of an email challenge, burning it; the users module's contact
    /// change calls it through the accounts provider.
    pub async fn verify_email_code(
        &self,
        challenge_id: &str,
        code: &str,
    ) -> Result<String, AppError> {
        self.verify_otp(OtpKind::Email, challenge_id, code).await
    }

    /// Signs in with an email code: the first verify signs up.
    pub async fn verify_email_otp(
        &self,
        challenge_id: &str,
        code: &str,
        sc: &SignInContext,
    ) -> Result<AuthPayload, AppError> {
        let email = self.verify_email_code(challenge_id, code).await?;
        let v = VerifiedSignIn {
            provider: AuthProvider::Email,
            subject: email.clone(),
            email: Some(email),
            email_verified: true,
            name: None,
        };
        self.sign_in(&v, sc).await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::{Harness, sign_in_ctx};
    use rb_kernel_core::enums::Locale;
    use rb_mod_auth_port::ParsedPhone;

    #[tokio::test]
    async fn verify_email_otp_rules() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let ctx = sign_in_ctx("d1");
        // a phone challenge is OTP_EXPIRED for the email verify
        let phone = ParsedPhone {
            e164: "+84900000001".into(),
            country: "VN".into(),
            prefix: "8490".into(),
        };
        let ch = h
            .cases
            .request_phone_otp(&phone, Locale::En, "1.1.1.1")
            .await
            .unwrap();
        let sms = h.sms.sent.lock().unwrap()[0].1.clone();
        let code = sms.split(' ').next().unwrap().to_owned();
        let e = h
            .cases
            .verify_email_otp(&ch.challenge_id, &code, &ctx)
            .await
            .unwrap_err();
        assert_eq!(e.code(), "OTP_EXPIRED");

        let ch = h
            .cases
            .request_email_otp("a@x.io", Locale::En, "1.1.1.1")
            .await
            .unwrap();
        let code = h.mailed_code("a@x.io");
        let first = h
            .cases
            .verify_email_otp(&ch.challenge_id, &code, &ctx)
            .await
            .unwrap();
        assert!(first.is_new_user);
        assert_eq!(h.members.rows.lock().unwrap()[0].email, "a@x.io");
        // the code is single use
        let e = h
            .cases
            .verify_email_otp(&ch.challenge_id, &code, &ctx)
            .await
            .unwrap_err();
        assert_eq!(e.code(), "OTP_EXPIRED");
        h.clear_cooldown("a@x.io").await;
        let ch = h
            .cases
            .request_email_otp("a@x.io", Locale::En, "1.1.1.1")
            .await
            .unwrap();
        let code = h.mailed_code("a@x.io");
        let next = h
            .cases
            .verify_email_otp(&ch.challenge_id, &code, &ctx)
            .await
            .unwrap();
        assert!(!next.is_new_user);
        assert_eq!(next.user.id, first.user.id);
    }
}
