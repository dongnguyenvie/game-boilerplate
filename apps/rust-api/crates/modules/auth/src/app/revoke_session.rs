use rb_kernel_core::AppError;
use rb_mod_auth_port::SignedOut;

use super::UseCases;
use super::session_issuer::forget_after_commit;

impl UseCases {
    /// Signs out one of the member's devices; `false` when the session is not the member's
    /// or ended already. A revoke publishes `auth.signedOut`.
    pub async fn revoke_session(&self, user_id: &str, session_id: &str) -> Result<bool, AppError> {
        let now = self.clock.now();
        // `in_tx` cannot borrow `self` in its closure, so the transaction is driven here: commit
        // on success, roll back on any error.
        let mut owned = self.db.begin().await?;
        let tx = &mut owned;
        let res: Result<bool, AppError> = async {
            let session = self.repo.find_session(tx.conn(), session_id).await?;
            let revoked = self
                .repo
                .revoke_own_session(tx.conn(), user_id, session_id, now)
                .await?;
            forget_after_commit(tx, self.cache.clone(), vec![session_id.to_owned()]);
            if revoked && let Some(s) = session.filter(|s| s.user_id == user_id) {
                let event = SignedOut {
                    user_id: user_id.to_owned(),
                    device_id: s.device_id,
                    session_id: session_id.to_owned(),
                };
                self.publish_signed_out(tx, &event).await?;
            }
            Ok(revoked)
        }
        .await;
        match res {
            Ok(v) => {
                owned.commit().await?;
                Ok(v)
            }
            Err(e) => {
                let _ = owned.rollback().await;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::{Harness, session_row};
    use crate::domain::session_cache_key;
    use rb_infra_cache::Cache;
    use std::time::Duration;

    async fn cached(h: &Harness, id: &str) {
        h.cache
            .set(&session_cache_key(id), b"x", Duration::from_secs(60))
            .await
            .unwrap();
    }
    async fn is_cached(h: &Harness, id: &str) -> bool {
        h.cache.get(&session_cache_key(id)).await.unwrap().is_some()
    }

    #[tokio::test]
    async fn revoke_session_rules() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        h.repo
            .sessions
            .lock()
            .unwrap()
            .push(session_row(&h, "s1", "u1", "d1", "t1"));
        cached(&h, "s1").await;
        // another member's session: false, nothing changes, no event
        assert!(!h.cases.revoke_session("u2", "s1").await.unwrap());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(h.repo.sessions.lock().unwrap()[0].revoked_at.is_none());
        assert!(h.events.topics().is_empty());
        // the owner revokes it once
        assert!(h.cases.revoke_session("u1", "s1").await.unwrap());
        h.until("auth.signedOut", || {
            h.events.topics() == vec!["auth.signedOut"]
        })
        .await;
        assert!(h.repo.sessions.lock().unwrap()[0].revoked_at.is_some());
        assert!(!is_cached(&h, "s1").await);
        assert!(!h.cases.revoke_session("u1", "s1").await.unwrap());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(h.events.topics().len(), 1);
    }
}
