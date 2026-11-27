use rb_kernel_core::AppError;
use rb_kernel_core::enums::AuthProvider;
use rb_mod_auth_port::AuthPayload;

use super::UseCases;
use super::otp::OtpKind;
use super::sign_in::{SignInContext, VerifiedSignIn};

impl UseCases {
    /// The verified E.164 number of a phone challenge, burning it.
    pub async fn verify_phone_code(
        &self,
        challenge_id: &str,
        code: &str,
    ) -> Result<String, AppError> {
        self.verify_otp(OtpKind::Phone, challenge_id, code).await
    }

    /// Signs in with an SMS code: the first verify signs up a phone-only member.
    pub async fn verify_phone_otp(
        &self,
        challenge_id: &str,
        code: &str,
        sc: &SignInContext,
    ) -> Result<AuthPayload, AppError> {
        let e164 = self.verify_phone_code(challenge_id, code).await?;
        let v = VerifiedSignIn {
            provider: AuthProvider::Phone,
            subject: e164,
            email: None,
            email_verified: false,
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
    async fn verify_phone_otp_rules() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let ctx = sign_in_ctx("d1");
        let phone = ParsedPhone {
            e164: "+84900000001".into(),
            country: "VN".into(),
            prefix: "8490".into(),
        };
        let code_of = |h: &Harness| {
            h.sms
                .sent
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .1
                .split(' ')
                .next()
                .unwrap()
                .to_owned()
        };
        let ch = h
            .cases
            .request_phone_otp(&phone, Locale::En, "1.1.1.1")
            .await
            .unwrap();
        let first = h
            .cases
            .verify_phone_otp(&ch.challenge_id, &code_of(&h), &ctx)
            .await
            .unwrap();
        assert!(first.is_new_user);
        // a phone-only member: the synthetic email is stored but hidden from the payload
        assert_eq!(first.user.email, None);
        let m = h.members.rows.lock().unwrap()[0].clone();
        assert!(m.email.ends_with("@phone.invalid"));
        assert_eq!(m.phone.as_deref(), Some("+84900000001"));
        h.clear_cooldown("+84900000001").await;
        let ch = h
            .cases
            .request_phone_otp(&phone, Locale::En, "1.1.1.1")
            .await
            .unwrap();
        let next = h
            .cases
            .verify_phone_otp(&ch.challenge_id, &code_of(&h), &ctx)
            .await
            .unwrap();
        assert!(!next.is_new_user);
        assert_eq!(next.user.id, first.user.id);
        assert_eq!(h.members.rows.lock().unwrap().len(), 1);
    }
}
