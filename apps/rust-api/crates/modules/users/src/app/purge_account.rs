use chrono::{DateTime, Utc};
use rb_infra_queue::{EnqueueOptions, JobError, JobResult, QueueExt};
use rb_infra_storage::StorageError;
use rb_kernel_core::AppError;
use rb_kernel_db::Tx;
use rb_mod_users_port::Purged;

use super::UseCases;
use crate::domain::jobs::{
    PURGE_ACCOUNT, PurgeAccountPayload, REVOKE_APPLE_GRANT, RevokeAppleGrantPayload, purge_job_id,
};

/// A failed attempt is retried with the job's backoff.
pub(super) fn retry(e: AppError) -> JobError {
    JobError::retry(e.to_string())
}

impl UseCases {
    /// The delayed `users.purge-account` job at `at`, with the id a restore cancels; the job
    /// re-checks the row, so a stale one is harmless.
    pub(super) async fn schedule_purge(
        &self,
        user_id: &str,
        at: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let delay = (at - self.clock.now()).to_std().unwrap_or_default();
        let payload = PurgeAccountPayload {
            user_id: user_id.to_owned(),
        };
        self.jobs
            .enqueue_json(
                PURGE_ACCOUNT,
                &payload,
                EnqueueOptions::new()
                    .delay(delay)
                    .dedupe_id(purge_job_id(user_id, at)),
            )
            .await
            .map(|_| ())
            .map_err(AppError::internal)
    }

    /// Queues the Apple revoke so a failing Apple call is retried and never blocks.
    pub(super) async fn schedule_apple_revoke(&self, refresh_token_enc: &str, client_id: &str) {
        let payload = RevokeAppleGrantPayload {
            refresh_token_enc: refresh_token_enc.to_owned(),
            client_id: client_id.to_owned(),
        };
        if let Err(e) = self
            .jobs
            .enqueue_json(REVOKE_APPLE_GRANT, &payload, EnqueueOptions::new())
            .await
        {
            tracing::warn!(error = %e, "apple revoke enqueue failed");
        }
    }

    /// Queues the purge and gives an Apple grant back. Failures are logged: the hourly sweep
    /// re-enqueues the purge.
    pub(super) async fn after_deletion(&self, user_id: &str, purge_at: DateTime<Utc>) {
        if let Err(e) = self.schedule_purge(user_id, purge_at).await {
            tracing::warn!(user_id, error = %e, "users: purge not scheduled");
        }
        match self.consumers.accounts.apple_grant_of(user_id).await {
            Ok(Some(g)) => {
                self.schedule_apple_revoke(&g.refresh_token_enc, &g.client_id)
                    .await
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "users: apple grant lookup failed"),
        }
    }

    /// The run of `users.purge-account`, 30 days after deletion. The users row stays as an
    /// anonymised tombstone so reports, ban-list entries and audit rows keep their reference;
    /// modules owning other member data listen to `users.purged`. Idempotent: a retry finds the
    /// member purged or finishes the rest.
    pub async fn run_purge_account(&self, payload: PurgeAccountPayload) -> JobResult {
        let now = self.clock.now();
        let id = payload.user_id;
        let Some(m) = self
            .repo
            .find_user(self.db.conn(), &id)
            .await
            .map_err(|e| retry(e.into()))?
        else {
            return Ok(());
        };
        // Restored, already purged, or never deleted: nothing to do.
        let Some(purge_after) = m.purge_after else {
            return Ok(());
        };
        if m.status != "DELETED" || m.purged_at.is_some() {
            return Ok(());
        }
        if purge_after > now {
            // Ran early (deleted, restored and deleted again): wait for the current date.
            return self.schedule_purge(&m.id, purge_after).await.map_err(retry);
        }
        // Storage first: once the rows are gone nothing points at the objects any more.
        self.delete_export_files(&m.id).await.map_err(retry)?;
        // `users.purged` commits with the purge, so a crash never leaves the other
        // modules' rows behind.
        let mut tx = self.db.begin().await.map_err(|e| retry(e.into()))?;
        if let Err(e) = self.purge_in(&mut tx, &m.id, now).await {
            let _ = tx.rollback().await;
            return Err(retry(e));
        }
        tx.commit().await.map_err(|e| retry(e.into()))?;
        tracing::info!(user_id = %m.id, "account_purged");
        Ok(())
    }

    async fn purge_in(
        &self,
        tx: &mut Tx<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        self.consumers.accounts.purge_member(tx.conn(), id).await?;
        self.repo.purge_user(tx.conn(), id, now).await?;
        self.publish_purged(
            tx,
            &Purged {
                user_id: id.to_owned(),
            },
        )
        .await
    }

    /// Removes every export file of the member before the purge drops the rows.
    async fn delete_export_files(&self, user_id: &str) -> Result<(), AppError> {
        for key in self
            .repo
            .export_storage_keys(self.db.conn(), user_id)
            .await?
        {
            match self.storage.delete(&key).await {
                Ok(()) | Err(StorageError::NotFound) => {}
                Err(e) => return Err(AppError::internal(e)),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn purge_account_job() {
        use crate::app::{DataExportRepository, Repository};
        use crate::domain::jobs::{PURGE_ACCOUNT, PurgeAccountPayload};
        use crate::infra::{PgDataExports, PgStore};
        use rb_infra_storage::ObjectStore;
        use rb_mod_users_port::PURGED;
        let Some((h, db)) = Harness::pg() else { return };
        let job = |id: &str| PurgeAccountPayload {
            user_id: id.to_owned(),
        };

        let id = seed_member(&db, "ACTIVE").await;
        let eid = rb_kernel_core::ids::new_string();
        let key = format!("exports/{id}/{eid}.zip");
        PgDataExports
            .create_export(db.conn(), &eid, &id, h.clock.now())
            .await
            .unwrap();
        PgDataExports
            .mark_export_ready(
                db.conn(),
                &eid,
                h.clock.now(),
                h.clock.now(),
                &key,
                "test-bucket",
                3,
            )
            .await
            .unwrap();
        h.storage
            .put(&key, b"zip".to_vec(), "application/zip")
            .await
            .unwrap();

        // Never deleted: nothing happens.
        h.cases.run_purge_account(job(&id)).await.unwrap();
        assert_eq!(outbox_count(&db, PURGED, &id).await, 0);

        let out = h.cases.delete_account(&id, Some("bye")).await.unwrap();
        h.queue.jobs.lock().unwrap().clear();

        // Early: the job schedules itself for the purge date and leaves the row.
        h.cases.run_purge_account(job(&id)).await.unwrap();
        {
            let jobs = h.queue.jobs.lock().unwrap();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].name, PURGE_ACCOUNT);
            assert_eq!(
                jobs[0].dedupe_id.as_deref(),
                Some(crate::domain::jobs::purge_job_id(&id, out.purge_at).as_str())
            );
        }
        assert!(h.storage.contains(&key));
        assert_eq!(outbox_count(&db, PURGED, &id).await, 0);

        // Due: tombstone, export rows and files gone, one `users.purged` row, the auth data purged.
        h.clock
            .advance(std::time::Duration::from_secs(31 * 24 * 3600));
        h.cases.run_purge_account(job(&id)).await.unwrap();
        let u = PgStore.find_user(db.conn(), &id).await.unwrap().unwrap();
        assert!(u.purged_at.is_some());
        assert_eq!(u.email, crate::domain::purged_email(&id));
        assert_eq!(
            (u.first_name, u.phone, u.deletion_reason),
            (None, None, None)
        );
        assert_eq!(
            rb_kernel_testkit::count_of(&db, "data_exports", "user_id", &id).await,
            0
        );
        assert!(!h.storage.contains(&key));
        assert_eq!(outbox_count(&db, PURGED, &id).await, 1);
        assert_eq!(
            h.accounts.purged_members.lock().unwrap().as_slice(),
            std::slice::from_ref(&id)
        );

        // Purged already: a retry is a no-op.
        h.cases.run_purge_account(job(&id)).await.unwrap();
        assert_eq!(outbox_count(&db, PURGED, &id).await, 1);

        // Restored before the job ran: a no-op.
        let back = seed_member(&db, "ACTIVE").await;
        h.cases.delete_account(&back, None).await.unwrap();
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET status = 'ACTIVE', deleted_at = NULL, purge_after = NULL WHERE id = $1::uuid",
            &[(&back).into()],
        )
        .await;
        h.cases.run_purge_account(job(&back)).await.unwrap();
        assert!(
            PgStore
                .find_user(db.conn(), &back)
                .await
                .unwrap()
                .unwrap()
                .purged_at
                .is_none()
        );

        // A retry after the files went but the rows stayed (NotFound is fine) finishes the purge.
        let half = seed_member(&db, "ACTIVE").await;
        let (heid, hkey) = (
            rb_kernel_core::ids::new_string(),
            "exports/gone.zip".to_owned(),
        );
        PgDataExports
            .create_export(db.conn(), &heid, &half, h.clock.now())
            .await
            .unwrap();
        PgDataExports
            .mark_export_ready(
                db.conn(),
                &heid,
                h.clock.now(),
                h.clock.now(),
                &hkey,
                "test-bucket",
                3,
            )
            .await
            .unwrap();
        h.cases.delete_account(&half, None).await.unwrap();
        h.clock
            .advance(std::time::Duration::from_secs(31 * 24 * 3600));
        h.cases.run_purge_account(job(&half)).await.unwrap();
        assert!(
            PgStore
                .find_user(db.conn(), &half)
                .await
                .unwrap()
                .unwrap()
                .purged_at
                .is_some()
        );
        assert_eq!(outbox_count(&db, PURGED, &half).await, 1);
    }

    #[tokio::test]
    async fn schedule_purge_payload() {
        use chrono::TimeDelta;
        use rb_kernel_core::Clock;
        let h = Harness::new();
        let at = h.clock.now() + TimeDelta::days(30);
        h.cases.schedule_purge("u1", at).await.unwrap();
        let jobs = h.queue.jobs.lock().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].name, "users.purge-account");
        assert_eq!(jobs[0].payload, serde_json::json!({"userId": "u1"}));
        assert_eq!(
            jobs[0].dedupe_id.as_deref(),
            Some(format!("purge:u1:{}", at.timestamp_millis()).as_str())
        );
        assert_eq!(
            jobs[0].delay,
            Some(std::time::Duration::from_secs(30 * 86400))
        );
    }
}
