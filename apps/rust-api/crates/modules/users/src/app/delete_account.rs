use chrono::{DateTime, TimeDelta, Utc};
use rb_kernel_core::AppError;
use rb_kernel_db::Tx;
use rb_mod_users_port::Deleted;

use super::UseCases;
use crate::domain::{DELETION_GRACE_DAYS, not_found};

/// When the account was deleted and when the purge removes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountDeletion {
    pub deleted_at: DateTime<Utc>,
    pub purge_at: DateTime<Utc>,
}

impl UseCases {
    /// No OTP or password; allowed for suspended and banned accounts. The data
    /// stays 30 days for a restore, then the delayed purge removes it. `users.deleted` is published
    /// in the same transaction; the sessions end right after it commits.
    pub async fn delete_account(
        &self,
        user_id: &str,
        reason: Option<&str>,
    ) -> Result<AccountDeletion, AppError> {
        // Read the clock once per run.
        let now = self.clock.now();
        let purge_after = now + TimeDelta::days(DELETION_GRACE_DAYS);
        let why = reason.map(str::trim).filter(|r| !r.is_empty());
        // `in_tx` cannot borrow `self` in its closure, so the transaction is driven here: commit
        // on success, roll back on any error.
        let mut tx = self.db.begin().await?;
        if let Err(err) = self
            .delete_in(&mut tx, user_id, now, purge_after, why)
            .await
        {
            let _ = tx.rollback().await;
            return Err(err);
        }
        tx.commit().await?;
        self.consumers.accounts.revoke_all_sessions(user_id).await?;
        self.after_deletion(user_id, purge_after).await;
        self.analytics
            .capture(user_id, "account_deleted", serde_json::Map::new());
        tracing::info!(user_id, "account_deleted");
        Ok(AccountDeletion {
            deleted_at: now,
            purge_at: purge_after,
        })
    }

    async fn delete_in(
        &self,
        tx: &mut Tx<'_>,
        user_id: &str,
        now: DateTime<Utc>,
        purge_after: DateTime<Utc>,
        reason: Option<&str>,
    ) -> Result<(), AppError> {
        if !self
            .repo
            .mark_deleted(tx.conn(), user_id, now, purge_after, reason)
            .await?
        {
            return Err(not_found());
        }
        self.publish_deleted(
            tx,
            &Deleted {
                user_id: user_id.to_owned(),
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn delete_account_rules() {
        use crate::app::Repository;
        use crate::domain::jobs::{PURGE_ACCOUNT, purge_job_id};
        use rb_kernel_core::codes;
        use rb_mod_users_port::DELETED;
        let Some((h, db)) = Harness::pg() else { return };
        let id = seed_member(&db, "SUSPENDED").await;
        let out = h
            .cases
            .delete_account(&id, Some("  moving  "))
            .await
            .unwrap();
        assert_eq!(out.deleted_at, h.clock.now());
        assert_eq!(out.purge_at, h.clock.now() + chrono::TimeDelta::days(30));

        let u = crate::infra::PgStore
            .find_user(db.conn(), &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(u.status, "DELETED");
        assert_eq!(u.status_before_deletion.as_deref(), Some("SUSPENDED"));
        assert_eq!(u.deletion_reason.as_deref(), Some("moving"));
        assert_eq!(u.purge_after, Some(out.purge_at));
        assert_eq!(outbox_count(&db, DELETED, &id).await, 1);
        assert_eq!(
            h.accounts.revoked_sessions.lock().unwrap().as_slice(),
            std::slice::from_ref(&id)
        );
        {
            let jobs = h.queue.jobs.lock().unwrap();
            let purge = jobs.iter().find(|j| j.name == PURGE_ACCOUNT).unwrap();
            assert_eq!(
                purge.dedupe_id.as_deref(),
                Some(purge_job_id(&id, out.purge_at).as_str())
            );
            assert_eq!(
                purge.delay,
                Some(std::time::Duration::from_secs(30 * 24 * 3600))
            );
        }

        // Already deleted, and no such member: NOT_FOUND, and no second event.
        let e = h.cases.delete_account(&id, None).await.unwrap_err();
        assert_eq!(e.code(), codes::NOT_FOUND);
        assert_eq!(outbox_count(&db, DELETED, &id).await, 1);
        let e = h
            .cases
            .delete_account(&rb_kernel_core::ids::new_string(), None)
            .await
            .unwrap_err();
        assert_eq!(e.code(), codes::NOT_FOUND);
    }
}
