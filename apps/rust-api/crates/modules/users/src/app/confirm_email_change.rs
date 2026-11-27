use rb_kernel_core::AppError;
use rb_kernel_core::enums::Locale;
use serde_json::json;
use std::collections::BTreeMap;

use super::UseCases;
use super::contact_change::{email_change_key, locale_of, unique_to_in_use};
use crate::domain::{is_placeholder_email, not_found, otp_expired};

impl UseCases {
    /// Replaces (or adds) the email identity, notifies the old address and returns the new
    /// one (step 2 of the email change).
    pub async fn confirm_email_change(
        &self,
        user_id: &str,
        code: &str,
    ) -> Result<String, AppError> {
        let key = email_change_key(user_id);
        let Some(p) = self.pending_change(&key).await? else {
            return Err(otp_expired());
        };
        let email = self
            .consumers
            .accounts
            .verify_email_otp(&p.challenge_id, code)
            .await?;
        self.assert_email_available(user_id, &email).await?;
        let mut tx = self.db.begin().await?;
        let (previous, locale) = match self.change_email_in(&mut tx, user_id, &email).await {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.rollback().await;
                return Err(e);
            }
        };
        tx.commit().await?;
        if let Err(e) = self.cache.delete(&[key.as_str()]).await {
            tracing::warn!(error = %e, "users: pending email change not cleared");
        }
        if !previous.is_empty() && previous != email && !is_placeholder_email(&previous) {
            self.send_email_changed_notice(user_id, &previous, locale_of(&locale))
                .await;
        }
        tracing::info!(user_id, "email_changed");
        Ok(email)
    }

    async fn change_email_in(
        &self,
        tx: &mut rb_kernel_db::Tx<'_>,
        user_id: &str,
        email: &str,
    ) -> Result<(String, String), AppError> {
        let accounts = &self.consumers.accounts;
        accounts.lock_identities(tx.conn(), user_id).await?;
        let Some(m) = self.repo.find_user(tx.conn(), user_id).await? else {
            return Err(not_found());
        };
        let now = self.clock.now();
        let mut previous = m.email.clone();
        let prev = accounts
            .set_email_identity(tx.conn(), user_id, email, now)
            .await?;
        if !prev.is_empty() {
            previous = prev;
        }
        // The email identity is the contact address.
        self.repo
            .set_email(tx.conn(), user_id, email, now)
            .await
            .map_err(unique_to_in_use)?;
        Ok((previous, m.locale))
    }

    async fn send_email_changed_notice(&self, user_id: &str, to: &str, locale: Locale) {
        let mut data = BTreeMap::new();
        data.insert("locale".into(), json!(locale.as_str()));
        if let Err(e) = self.mail.send("email-changed-notice", to, &data).await {
            tracing::warn!(user_id, error = %e, "email change notice failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::contact_change::{PendingChange, email_change_key};
    use crate::app::Repository;
    use crate::app::testing::*;
    use rb_kernel_core::codes;

    async fn pend(h: &Harness, id: &str, email: &str) {
        h.cases
            .set_pending_change(
                &email_change_key(id),
                &PendingChange {
                    challenge_id: "chal".into(),
                    value: email.to_owned(),
                },
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn confirm_email_change_rules() {
        use rb_infra_cache::Cache;
        let Some((h, db)) = Harness::pg() else { return };
        let old = rb_kernel_testkit::email("old");
        let id = rb_kernel_testkit::seed_user(&db, &old).await;

        // No pending change: the code is no longer valid.
        let e = h
            .cases
            .confirm_email_change(&id, "123456")
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::OTP_EXPIRED);

        let new = rb_kernel_testkit::email("new");
        pend(&h, &id, &new).await;
        *h.accounts.otp_email.lock().unwrap() = Some(new.clone());
        *h.accounts.previous_email.lock().unwrap() = old.clone();
        let got = h.cases.confirm_email_change(&id, "123456").await.unwrap();
        assert_eq!(got, new);
        let u = crate::infra::PgStore
            .find_user(db.conn(), &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(u.email, new);
        assert_eq!(
            h.accounts.email_identity_calls.lock().unwrap().as_slice(),
            [(id.clone(), new.clone())]
        );
        assert_eq!(
            h.accounts.identity_locks.lock().unwrap().as_slice(),
            std::slice::from_ref(&id)
        );
        assert!(h.cache.get(&email_change_key(&id)).await.unwrap().is_none());
        assert_eq!(h.mail.to(&old).len(), 1, "notice to the old address");
        assert!(h.mail.to(&new).is_empty());

        // A placeholder old address is never mailed.
        let phone_only = rb_kernel_testkit::seed_user(
            &db,
            &crate::domain::phone_user_email(&rb_kernel_core::ids::new_string()),
        )
        .await;
        let n2 = rb_kernel_testkit::email("new2");
        pend(&h, &phone_only, &n2).await;
        *h.accounts.otp_email.lock().unwrap() = Some(n2.clone());
        *h.accounts.previous_email.lock().unwrap() = String::new();
        h.cases
            .confirm_email_change(&phone_only, "1")
            .await
            .unwrap();
        assert_eq!(h.mail.sent().len(), 1);

        // The users row refuses an address another member holds: IDENTITY_IN_USE, row unchanged.
        let other = rb_kernel_testkit::email("other");
        rb_kernel_testkit::seed_user(&db, &other).await;
        pend(&h, &id, &other).await;
        *h.accounts.otp_email.lock().unwrap() = Some(other.clone());
        let e = h.cases.confirm_email_change(&id, "1").await.unwrap_err();
        assert_eq!(e.code(), codes::IDENTITY_IN_USE);
        let u = crate::infra::PgStore
            .find_user(db.conn(), &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(u.email, new);
    }
}
