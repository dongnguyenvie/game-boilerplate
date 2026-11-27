use rb_kernel_core::AppError;
use rb_mod_auth_port::SignedOut;

use super::UseCases;
use super::session_issuer::forget_after_commit;

impl UseCases {
    /// Ends the session of this device and publishes `auth.signedOut`.
    pub async fn sign_out(&self, session_id: &str) -> Result<(), AppError> {
        let now = self.clock.now();
        // `in_tx` cannot borrow `self` in its closure, so the transaction is driven here: commit
        // on success, roll back on any error.
        let mut owned = self.db.begin().await?;
        let tx = &mut owned;
        let res: Result<(), AppError> = async {
            let session = self.repo.find_session(tx.conn(), session_id).await?;
            self.repo.revoke_session(tx.conn(), session_id, now).await?;
            forget_after_commit(tx, self.cache.clone(), vec![session_id.to_owned()]);
            let Some(s) = session else {
                return Ok(());
            };
            let event = SignedOut {
                user_id: s.user_id,
                device_id: s.device_id,
                session_id: session_id.to_owned(),
            };
            self.publish_signed_out(tx, &event).await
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
    use crate::app::testing::{Harness, session_row, sign_in_ctx};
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
    async fn sign_out_rules() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let _ = sign_in_ctx("d1");
        h.repo
            .sessions
            .lock()
            .unwrap()
            .push(session_row(&h, "s1", "u1", "d1", "t1"));
        cached(&h, "s1").await;
        h.cases.sign_out("s1").await.unwrap();
        assert!(h.repo.sessions.lock().unwrap()[0].revoked_at.is_some());
        h.until("auth.signedOut", || {
            h.events.topics() == vec!["auth.signedOut"]
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!is_cached(&h, "s1").await);
        let e = h.events.0.lock().unwrap()[0].1.clone();
        assert_eq!(e["userId"], "u1");
        assert_eq!(e["deviceId"], "d1");
        assert_eq!(e["sessionId"], "s1");
        // an unknown session is a quiet success without an event
        h.cases.sign_out("nope").await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(h.events.topics().len(), 1);
    }
}
