use std::time::Duration;

use rb_infra_ratelimit::Rule;
use rb_infra_security::sha256_hex;
use rb_kernel_core::AppError;
use rb_kernel_core::enums::MemberStatus;
use rb_kernel_db::Tx;
use rb_mod_auth_port::{AuthPayload, ClientMeta, DeviceInput};
use rb_mod_users_port::Restored;

use super::UseCases;
use crate::domain::jobs::purge_job_id;
use crate::domain::{account_banned, account_suspended, restore_unavailable};

/// The per-IP limit of `restoreAccount`: 10 per 10 minutes.
const RESTORE_RATE_LIMIT: u32 = 10;
const RESTORE_RATE_WINDOW: Duration = Duration::from_secs(10 * 60);

impl UseCases {
    /// Counts a `restoreAccount` call of the client address (`member.restoreAccount`, 10 per 10
    /// minutes): the wait before the next allowed call when refused. A limiter error lets the call
    /// through (fail open).
    pub async fn restore_retry_after(&self, ip: &str) -> Option<Duration> {
        let key = format!("rl:member.restoreAccount:ip:{}", sha256_hex(ip.as_bytes()));
        let rule = Rule {
            limit: RESTORE_RATE_LIMIT,
            window: RESTORE_RATE_WINDOW,
        };
        match self.limiter.allow(&key, rule).await {
            Ok(o) if !o.allowed => Some(o.retry_after),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "users: restore rate limit skipped");
                None
            }
        }
    }

    /// Redeems the token of the `ACCOUNT_PENDING_DELETION` sign-in error, sets the status
    /// back (ACTIVE, or ONBOARDING if it never finished; a suspension comes back) and opens a
    /// session. `users.restored` is published in the same transaction.
    pub async fn restore_account(
        &self,
        token: &str,
        device: &DeviceInput,
        meta: &ClientMeta,
    ) -> Result<AuthPayload, AppError> {
        let accounts = &self.consumers.accounts;
        let Some(user_id) = accounts.redeem_restore_token(token).await? else {
            return Err(restore_unavailable());
        };
        let now = self.clock.now();
        let m = self.repo.find_user(self.db.conn(), &user_id).await?;
        let purge_after = match &m {
            Some(m)
                if m.status == MemberStatus::Deleted.as_str()
                    && m.purged_at.is_none()
                    && m.purge_after.is_some_and(|p| p > now) =>
            {
                m.purge_after
            }
            _ => None,
        };
        let (Some(m), Some(purge_after)) = (m, purge_after) else {
            return Err(restore_unavailable());
        };
        let mut status = if m.onboarding_completed_at.is_some() {
            MemberStatus::Active.as_str()
        } else {
            MemberStatus::Onboarding.as_str()
        };
        // A suspension or ban survives the deletion.
        if let Some(prev) = m.status_before_deletion.as_deref()
            && (prev == MemberStatus::Suspended.as_str() || prev == MemberStatus::Banned.as_str())
        {
            status = if prev == MemberStatus::Banned.as_str() {
                MemberStatus::Banned.as_str()
            } else {
                MemberStatus::Suspended.as_str()
            };
        }
        if status == MemberStatus::Banned.as_str() {
            return Err(account_banned());
        }
        let mut tx = self.db.begin().await?;
        if let Err(err) = self.restore_in(&mut tx, &user_id, status, now).await {
            let _ = tx.rollback().await;
            return Err(err);
        }
        tx.commit().await?;
        if let Err(e) = self.jobs.cancel(&purge_job_id(&user_id, purge_after)).await {
            tracing::warn!(user_id = %user_id, error = %e, "purge job cancel failed");
        }
        tracing::info!(user_id = %user_id, "account_restored");
        if status == MemberStatus::Suspended.as_str() && m.suspended_until.is_none_or(|u| u > now) {
            return Err(account_suspended(m.suspended_until));
        }
        accounts.start_session(&user_id, device, meta).await
    }

    async fn restore_in(
        &self,
        tx: &mut Tx<'_>,
        user_id: &str,
        status: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), AppError> {
        if !self.repo.restore(tx.conn(), user_id, status, now).await? {
            return Err(restore_unavailable());
        }
        self.publish_restored(
            tx,
            &Restored {
                user_id: user_id.to_owned(),
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    use rb_kernel_core::codes;
    use rb_mod_auth_port::{ClientMeta, DeviceInput};
    use rb_mod_users_port::RESTORED;

    fn device() -> DeviceInput {
        DeviceInput {
            device_id: "d1".into(),
            platform: "IOS".into(),
            device_name: None,
            app_version: None,
        }
    }

    /// A member in `status` that deleted the account and holds a restore token `tok`.
    async fn deleted(h: &Harness, db: &rb_kernel_db::Db, status: &str, tok: &str) -> String {
        let id = seed_member(db, status).await;
        h.cases.delete_account(&id, None).await.unwrap();
        h.accounts
            .restore_tokens
            .lock()
            .unwrap()
            .insert(tok.to_owned(), id.clone());
        id
    }

    async fn status_of(db: &rb_kernel_db::Db, id: &str) -> (String, bool) {
        rb_kernel_testkit::fetch_string_bool(
            db,
            "SELECT status, deleted_at IS NULL FROM users WHERE id = $1::uuid",
            &[id.into()],
        )
        .await
    }

    #[tokio::test]
    async fn restore_account_rules() {
        let Some((h, db)) = Harness::pg() else { return };
        let meta = ClientMeta::default();

        // ACTIVE comes back ACTIVE and gets a session; one `users.restored` row.
        let id = deleted(&h, &db, "ACTIVE", "t-active").await;
        let p = h
            .cases
            .restore_account("t-active", &device(), &meta)
            .await
            .unwrap();
        assert_eq!(p.user.id, id);
        assert_eq!(status_of(&db, &id).await, ("ACTIVE".into(), true));
        assert_eq!(outbox_count(&db, RESTORED, &id).await, 1);
        assert_eq!(
            h.accounts.started_sessions.lock().unwrap().as_slice(),
            std::slice::from_ref(&id)
        );

        // The token is single use.
        let e = h
            .cases
            .restore_account("t-active", &device(), &meta)
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::RESTORE_UNAVAILABLE);
        assert_eq!(outbox_count(&db, RESTORED, &id).await, 1);

        // Never finished onboarding: ONBOARDING.
        let fresh = rb_kernel_testkit::seed_user(&db, &rb_kernel_testkit::email("rs")).await;
        h.cases.delete_account(&fresh, None).await.unwrap();
        h.accounts
            .restore_tokens
            .lock()
            .unwrap()
            .insert("t-onb".into(), fresh.clone());
        h.cases
            .restore_account("t-onb", &device(), &meta)
            .await
            .unwrap();
        assert_eq!(status_of(&db, &fresh).await.0, "ONBOARDING");

        // A suspension survives: restored as SUSPENDED, answered ACCOUNT_SUSPENDED with `until`.
        let sus = deleted(&h, &db, "SUSPENDED", "t-sus").await;
        let until = h.clock.now() + chrono::TimeDelta::days(7);
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET suspended_until = $2 WHERE id = $1::uuid",
            &[(&sus).into(), until.into()],
        )
        .await;
        let e = h
            .cases
            .restore_account("t-sus", &device(), &meta)
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::ACCOUNT_SUSPENDED);
        assert_eq!(
            e.extra().get("until"),
            Some(&serde_json::json!(
                until.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
            ))
        );
        assert_eq!(status_of(&db, &sus).await, ("SUSPENDED".into(), true));
        assert_eq!(outbox_count(&db, RESTORED, &sus).await, 1);

        // A ban survives: refused, the account stays DELETED.
        let banned = deleted(&h, &db, "BANNED", "t-ban").await;
        let e = h
            .cases
            .restore_account("t-ban", &device(), &meta)
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::ACCOUNT_BANNED);
        assert_eq!(status_of(&db, &banned).await, ("DELETED".into(), false));
        assert_eq!(outbox_count(&db, RESTORED, &banned).await, 0);

        // Purged: nothing to restore.
        let purged = deleted(&h, &db, "ACTIVE", "t-purged").await;
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET purged_at = now() WHERE id = $1::uuid",
            &[(&purged).into()],
        )
        .await;
        let e = h
            .cases
            .restore_account("t-purged", &device(), &meta)
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::RESTORE_UNAVAILABLE);

        // Past the 30 days: unavailable. An unknown token too.
        let late = deleted(&h, &db, "ACTIVE", "t-late").await;
        h.clock
            .advance(std::time::Duration::from_secs(31 * 24 * 3600));
        let e = h
            .cases
            .restore_account("t-late", &device(), &meta)
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::RESTORE_UNAVAILABLE);
        assert_eq!(status_of(&db, &late).await.0, "DELETED");
        let e = h
            .cases
            .restore_account("nope", &device(), &meta)
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::RESTORE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn restore_rate_limit() {
        let h = Harness::new();
        for n in 1..=10 {
            assert!(
                h.cases.restore_retry_after("9.9.9.9").await.is_none(),
                "call {n}"
            );
        }
        let wait = h.cases.restore_retry_after("9.9.9.9").await;
        assert!(
            wait.is_some_and(|d| d <= std::time::Duration::from_secs(600)),
            "the 11th is refused"
        );
        assert!(
            h.cases.restore_retry_after("8.8.8.8").await.is_none(),
            "per address"
        );
    }
}
