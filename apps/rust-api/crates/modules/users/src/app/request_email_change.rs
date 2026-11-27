use rb_kernel_core::AppError;
use rb_kernel_core::enums::Locale;
use rb_kernel_core::validate;

use super::UseCases;
use super::contact_change::{ContactChangeRequest, PendingChange, chosen_locale, email_change_key};
use crate::domain::{CONTACT_CHANGE_TTL, invalid_email};

impl UseCases {
    /// Sends a code to the new address (step 1 of the email change; the OTP rules apply).
    pub async fn request_email_change(
        &self,
        user_id: &str,
        raw_email: &str,
        locale: Option<Locale>,
        ip: &str,
    ) -> Result<ContactChangeRequest, AppError> {
        let email = validate::normalize_email(raw_email);
        if !validate::email(&email) {
            return Err(invalid_email());
        }
        let m = self.own_row(user_id).await?;
        self.assert_email_available(user_id, &email).await?;
        let c = self
            .consumers
            .accounts
            .request_email_otp(&email, chosen_locale(locale, &m.locale), ip)
            .await?;
        self.set_pending_change(
            &email_change_key(user_id),
            &PendingChange {
                challenge_id: c.challenge_id,
                value: email,
            },
        )
        .await?;
        Ok(ContactChangeRequest {
            resend_available_at: c.resend_available_at,
            expires_at: self.clock.now()
                + chrono::TimeDelta::from_std(CONTACT_CHANGE_TTL).unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    use rb_kernel_core::Clock;
    use rb_kernel_core::codes;

    async fn pending(h: &Harness, key: &str) -> serde_json::Value {
        use rb_infra_cache::Cache;
        let raw = h
            .cache
            .get(key)
            .await
            .unwrap()
            .expect("pending change stored");
        serde_json::from_slice(&raw).unwrap()
    }

    #[tokio::test]
    async fn request_email_change_rules() {
        let h = Harness::with_user("u1");
        let e = h
            .cases
            .request_email_change("u1", "not-an-email", None, "1.1.1.1")
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::INVALID_EMAIL);

        h.accounts
            .taken_emails
            .lock()
            .unwrap()
            .insert("taken@example.test".into());
        let e = h
            .cases
            .request_email_change("u1", "taken@example.test", None, "ip")
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::IDENTITY_IN_USE);
        assert!(
            h.accounts.otp_requests.lock().unwrap().is_empty(),
            "no code mailed on a refusal"
        );

        let r = h
            .cases
            .request_email_change("u1", "  New@Example.test ", None, "ip")
            .await
            .unwrap();
        assert_eq!(
            r.resend_available_at,
            h.accounts.resend_at.lock().unwrap().unwrap()
        );
        assert_eq!(r.expires_at, h.clock.now() + chrono::TimeDelta::minutes(10));
        assert_eq!(
            pending(&h, "email-change:u1").await,
            serde_json::json!({"challengeId": "chal-1", "value": "new@example.test"})
        );
        let (to, locale) = h.accounts.otp_requests.lock().unwrap()[0].clone();
        assert_eq!(
            (to.as_str(), locale),
            ("new@example.test", rb_kernel_core::enums::Locale::En)
        );
        assert_eq!(
            h.cases
                .request_email_change("zz", "a@example.test", None, "ip")
                .await
                .unwrap_err()
                .status(),
            404
        );
    }
}
