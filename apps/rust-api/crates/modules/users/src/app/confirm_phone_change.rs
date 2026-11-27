use rb_kernel_core::AppError;

use super::UseCases;
use super::contact_change::{locale_of, phone_change_key, unique_to_in_use};
use crate::domain::otp_expired;

impl UseCases {
    /// Adds or replaces the phone identity and returns the new E.164 number (step 2
    /// of the phone change); the old number gets a notice.
    pub async fn confirm_phone_change(
        &self,
        user_id: &str,
        code: &str,
    ) -> Result<String, AppError> {
        let key = phone_change_key(user_id);
        let Some(p) = self.pending_change(&key).await? else {
            return Err(otp_expired());
        };
        let accounts = &self.consumers.accounts;
        let phone = accounts.verify_phone_otp(&p.challenge_id, code).await?;
        self.assert_phone_available(user_id, &phone).await?;
        let mut tx = self.db.begin().await?;
        let (previous, locale) = match self.change_phone_in(&mut tx, user_id, &phone).await {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.rollback().await;
                return Err(e);
            }
        };
        tx.commit().await?;
        if let Err(e) = self.cache.delete(&[key.as_str()]).await {
            tracing::warn!(error = %e, "users: pending phone change not cleared");
        }
        tracing::info!(user_id, "phone_changed");
        if !previous.is_empty() && previous != phone {
            // Not awaited, so a slow gateway never delays the change.
            let accounts = self.consumers.accounts.clone();
            let new = phone.clone();
            tokio::spawn(async move {
                accounts
                    .send_phone_changed_notice(&previous, &new, locale_of(&locale))
                    .await;
            });
        }
        Ok(phone)
    }

    async fn change_phone_in(
        &self,
        tx: &mut rb_kernel_db::Tx<'_>,
        user_id: &str,
        phone: &str,
    ) -> Result<(String, String), AppError> {
        let accounts = &self.consumers.accounts;
        accounts.lock_identities(tx.conn(), user_id).await?;
        let now = self.clock.now();
        let previous = accounts
            .set_phone_identity(tx.conn(), user_id, phone, now)
            .await?;
        self.repo
            .set_phone(tx.conn(), user_id, phone, now)
            .await
            .map_err(unique_to_in_use)?;
        let locale = self
            .repo
            .find_user(tx.conn(), user_id)
            .await?
            .map(|m| m.locale)
            .unwrap_or_default();
        Ok((previous, locale))
    }
}

#[cfg(test)]
mod tests {
    use super::super::contact_change::{PendingChange, phone_change_key};
    use crate::app::Repository;
    use crate::app::testing::*;
    use rb_kernel_core::codes;

    #[tokio::test]
    async fn confirm_phone_change_rules() {
        use rb_infra_cache::Cache;
        let Some((h, db)) = Harness::pg() else { return };
        let id = rb_kernel_testkit::seed_user(&db, &rb_kernel_testkit::email("ph")).await;

        let e = h
            .cases
            .confirm_phone_change(&id, "123456")
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::OTP_EXPIRED);

        let n = format!(
            "+8490{}",
            rb_kernel_core::ids::new_string()[24..31].replace(|c: char| !c.is_ascii_digit(), "7")
        );
        h.cases
            .set_pending_change(
                &phone_change_key(&id),
                &PendingChange {
                    challenge_id: "chal".into(),
                    value: n.clone(),
                },
            )
            .await
            .unwrap();
        *h.accounts.otp_phone.lock().unwrap() = Some(n.clone());
        *h.accounts.previous_phone.lock().unwrap() = "+84900000001".into();
        let got = h.cases.confirm_phone_change(&id, "123456").await.unwrap();
        assert_eq!(got, n);
        let u = crate::infra::PgStore
            .find_user(db.conn(), &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(u.phone.as_deref(), Some(n.as_str()));
        assert_eq!(
            h.accounts.phone_identity_calls.lock().unwrap().as_slice(),
            [(id.clone(), n.clone())]
        );
        assert_eq!(
            h.accounts.identity_locks.lock().unwrap().as_slice(),
            std::slice::from_ref(&id)
        );
        assert!(h.cache.get(&phone_change_key(&id)).await.unwrap().is_none());

        // The notice goes to the previous number from a spawned task.
        for _ in 0..100 {
            if !h.accounts.phone_notices.lock().unwrap().is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(
            h.accounts.phone_notices.lock().unwrap().as_slice(),
            [("+84900000001".to_owned(), n)]
        );
    }
}
