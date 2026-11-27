use rb_kernel_core::AppError;
use rb_kernel_core::enums::Locale;

use super::UseCases;
use super::contact_change::{ContactChangeRequest, PendingChange, chosen_locale, phone_change_key};
use crate::domain::CONTACT_CHANGE_TTL;

impl UseCases {
    /// Sends a code to the new number: links the first phone or changes it (step 1
    /// of the phone change).
    pub async fn request_phone_change(
        &self,
        user_id: &str,
        raw_phone: &str,
        country: &str,
        locale: Option<Locale>,
        ip: &str,
    ) -> Result<ContactChangeRequest, AppError> {
        let m = self.own_row(user_id).await?;
        let accounts = &self.consumers.accounts;
        let phone = accounts.parse_phone(raw_phone, country)?;
        self.assert_phone_available(user_id, &phone.e164).await?;
        let c = accounts
            .request_phone_otp(&phone, chosen_locale(locale, &m.locale), ip)
            .await?;
        self.set_pending_change(
            &phone_change_key(user_id),
            &PendingChange {
                challenge_id: c.challenge_id,
                value: phone.e164,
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
    async fn request_phone_change_rules() {
        let h = Harness::with_user("u1");
        let r = h
            .cases
            .request_phone_change("u1", "0912 345 678", "VN", None, "ip")
            .await
            .unwrap();
        assert_eq!(
            h.accounts.parsed.lock().unwrap()[0],
            ("0912 345 678".to_owned(), "VN".to_owned())
        );
        assert_eq!(r.expires_at, h.clock.now() + chrono::TimeDelta::minutes(10));
        assert_eq!(
            pending(&h, "phone-change:u1").await,
            serde_json::json!({"challengeId": "chal-2", "value": "+84912345678"})
        );
        let (to, _) = h.accounts.otp_requests.lock().unwrap()[0].clone();
        assert_eq!(to, "+84912345678");

        h.accounts
            .taken_phones
            .lock()
            .unwrap()
            .insert("+84912345678".into());
        let e = h
            .cases
            .request_phone_change("u1", "0912345678", "VN", None, "ip")
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::IDENTITY_IN_USE);
    }
}
