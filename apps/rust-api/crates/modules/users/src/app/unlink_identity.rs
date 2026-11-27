use rb_kernel_core::AppError;
use rb_kernel_core::enums::AuthProvider;
use rb_mod_auth_port::UserIdentity;

use super::UseCases;
use crate::domain::{contact_email_of, last_identity, not_found, phone_user_email};

impl UseCases {
    /// Removes a sign-in method, keeps `users.email` and `users.phone` in line
    /// under the member's identities lock; an unlinked Apple identity gives its grant
    /// back to Apple too. `LAST_IDENTITY` when it is the only one, `NOT_FOUND` when it is
    /// not the member's.
    pub async fn unlink_identity(&self, user_id: &str, identity_id: &str) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        let removed = match self.unlink_in(&mut tx, user_id, identity_id).await {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.rollback().await;
                return Err(e);
            }
        };
        tx.commit().await?;
        if let (Some(enc), Some(client)) = (&removed.refresh_token_enc, &removed.client_id) {
            self.schedule_apple_revoke(enc, client).await;
        }
        Ok(())
    }

    async fn unlink_in(
        &self,
        tx: &mut rb_kernel_db::Tx<'_>,
        user_id: &str,
        identity_id: &str,
    ) -> Result<UserIdentity, AppError> {
        let accounts = &self.consumers.accounts;
        accounts.lock_identities(tx.conn(), user_id).await?;
        let identities = accounts.identities(tx.conn(), user_id).await?;
        let Some(idx) = identities.iter().rposition(|i| i.id == identity_id) else {
            return Err(not_found());
        };
        if identities.len() <= 1 {
            return Err(last_identity());
        }
        let removed = identities[idx].clone();
        accounts.delete_identity(tx.conn(), &removed.id).await?;
        let rest: Vec<UserIdentity> = identities
            .into_iter()
            .enumerate()
            .filter_map(|(i, v)| (i != idx).then_some(v))
            .collect();
        let is_phone = removed.provider == AuthProvider::Phone.as_str();
        let email = contact_email_of(&rest);
        // No email left (only a phone remains): the placeholder.
        let set_email = if !email.is_empty() {
            Some(email)
        } else if !is_phone {
            Some(phone_user_email(user_id))
        } else {
            None
        };
        self.repo
            .set_contact_after_unlink(
                tx.conn(),
                user_id,
                set_email.as_deref(),
                is_phone,
                self.clock.now(),
            )
            .await?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::Repository;
    use crate::app::testing::*;
    use crate::domain::jobs::REVOKE_APPLE_GRANT;
    use chrono::TimeZone;
    use rb_kernel_core::codes;
    use rb_mod_auth_port::UserIdentity;

    fn identity(user: &str, id: &str, provider: &str, email: Option<&str>, n: u32) -> UserIdentity {
        let at = chrono::Utc.with_ymd_and_hms(2026, 11, 1, 9, n, 0).unwrap();
        UserIdentity {
            id: id.to_owned(),
            user_id: user.to_owned(),
            provider: provider.to_owned(),
            provider_user_id: format!("{provider}-{id}"),
            email: email.map(str::to_owned),
            email_verified: true,
            refresh_token_enc: None,
            client_id: None,
            created_at: at,
            updated_at: at,
        }
    }

    async fn contact(db: &rb_kernel_db::Db, id: &str) -> (String, Option<String>) {
        let u = crate::infra::PgStore
            .find_user(db.conn(), id)
            .await
            .unwrap()
            .unwrap();
        (u.email, u.phone)
    }

    #[tokio::test]
    async fn unlink_identity_rules() {
        let Some((h, db)) = Harness::pg() else { return };
        // The fixed addresses below are unique in `users`: clear what an earlier run left.
        rb_kernel_testkit::exec(
            &db,
            "DELETE FROM users WHERE phone = '+84911111111' OR email IN \
             ('g@example.test', 'g2@example.test', 'ap@example.test', 'k@example.test', 'a@example.test')",
            &[],
        )
        .await;
        let id = rb_kernel_testkit::seed_user(&db, &rb_kernel_testkit::email("ul")).await;
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET phone = '+84911111111' WHERE id = $1::uuid",
            &[(&id).into()],
        )
        .await;
        let put = |list: Vec<UserIdentity>| *h.accounts.identities.lock().unwrap() = list;

        // The only identity stays; another member's (or an unknown) one is not found.
        put(vec![identity(
            &id,
            "i1",
            "EMAIL",
            Some("a@example.test"),
            1,
        )]);
        let e = h.cases.unlink_identity(&id, "i1").await.unwrap_err();
        assert_eq!(e.code(), codes::LAST_IDENTITY);
        put(vec![
            identity(&id, "i1", "EMAIL", Some("a@example.test"), 1),
            identity("someone-else", "x9", "GOOGLE", Some("z@example.test"), 2),
        ]);
        let e = h.cases.unlink_identity(&id, "x9").await.unwrap_err();
        assert_eq!(e.code(), codes::NOT_FOUND);

        // Unlinking the email identity: users.email becomes the next contact address.
        put(vec![
            identity(&id, "i1", "EMAIL", Some("a@example.test"), 1),
            identity(&id, "i2", "GOOGLE", Some("g@example.test"), 2),
            identity(&id, "i3", "PHONE", None, 3),
        ]);
        h.cases.unlink_identity(&id, "i1").await.unwrap();
        assert_eq!(contact(&db, &id).await.0, "g@example.test");
        assert_eq!(
            h.accounts.deleted_identities.lock().unwrap().as_slice(),
            ["i1"]
        );
        assert!(
            h.accounts
                .identity_locks
                .lock()
                .unwrap()
                .iter()
                .all(|u| *u == id)
        );

        // Unlinking the phone identity clears users.phone and keeps the address.
        h.cases.unlink_identity(&id, "i3").await.unwrap();
        assert_eq!(contact(&db, &id).await, ("g@example.test".to_owned(), None));

        // Only a phone left after an email-kind unlink: the placeholder address.
        let p = rb_kernel_testkit::seed_user(&db, &rb_kernel_testkit::email("ul2")).await;
        put(vec![
            identity(&p, "j1", "GOOGLE", Some("g2@example.test"), 1),
            identity(&p, "j2", "PHONE", None, 2),
        ]);
        h.cases.unlink_identity(&p, "j1").await.unwrap();
        assert_eq!(
            contact(&db, &p).await.0,
            crate::domain::phone_user_email(&p)
        );

        // An Apple grant is queued for revocation.
        let a = rb_kernel_testkit::seed_user(&db, &rb_kernel_testkit::email("ul3")).await;
        let mut apple = identity(&a, "k1", "APPLE", Some("ap@example.test"), 1);
        apple.refresh_token_enc = Some("enc".into());
        apple.client_id = Some("com.example".into());
        put(vec![
            apple,
            identity(&a, "k2", "EMAIL", Some("k@example.test"), 2),
        ]);
        h.cases.unlink_identity(&a, "k1").await.unwrap();
        let jobs = h.queue.jobs.lock().unwrap();
        let j = jobs.iter().find(|j| j.name == REVOKE_APPLE_GRANT).unwrap();
        assert_eq!(
            j.payload,
            serde_json::json!({"refreshTokenEnc": "enc", "clientId": "com.example"})
        );
    }
}
