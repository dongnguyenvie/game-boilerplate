use rb_kernel_core::AppError;
use rb_mod_auth_port::SignedOutEverywhere;

use super::UseCases;
use super::session_issuer::forget_after_commit;

impl UseCases {
    /// Ends every session of the member and publishes `auth.signedOutEverywhere`.
    pub async fn sign_out_everywhere(&self, user_id: &str) -> Result<(), AppError> {
        let now = self.clock.now();
        // `in_tx` cannot borrow `self` in its closure, so the transaction is driven here: commit
        // on success, roll back on any error.
        let mut owned = self.db.begin().await?;
        let tx = &mut owned;
        let res: Result<(), AppError> = async {
            let revoked = self
                .repo
                .revoke_all_sessions(tx.conn(), user_id, now)
                .await?;
            forget_after_commit(tx, self.cache.clone(), revoked);
            let event = SignedOutEverywhere {
                user_id: user_id.to_owned(),
            };
            self.publish_signed_out_everywhere(tx, &event).await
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

    /// Ends every session of the member without an event.
    pub async fn revoke_all_sessions(&self, user_id: &str) -> Result<(), AppError> {
        let now = self.clock.now();
        let revoked = self
            .repo
            .revoke_all_sessions(self.db.conn(), user_id, now)
            .await?;
        self.forget_now(revoked).await;
        Ok(())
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
    async fn sign_out_everywhere_rules() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        for (id, user) in [("s1", "u1"), ("s2", "u1"), ("s3", "u2")] {
            h.repo
                .sessions
                .lock()
                .unwrap()
                .push(session_row(&h, id, user, "d", id));
            cached(&h, id).await;
        }
        h.cases.sign_out_everywhere("u1").await.unwrap();
        h.until("auth.signedOutEverywhere", || {
            h.events.topics() == vec!["auth.signedOutEverywhere"]
        })
        .await;
        let live: Vec<String> = h
            .repo
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.revoked_at.is_none())
            .map(|s| s.id.clone())
            .collect();
        assert_eq!(live, vec!["s3"]);
        assert!(!is_cached(&h, "s1").await);
        assert!(!is_cached(&h, "s2").await);
        assert!(is_cached(&h, "s3").await);
        assert_eq!(h.events.0.lock().unwrap()[0].1["userId"], "u1");
        // revoke_all_sessions ends the rest without an event
        h.cases.revoke_all_sessions("u2").await.unwrap();
        assert!(
            h.repo
                .sessions
                .lock()
                .unwrap()
                .iter()
                .all(|s| s.revoked_at.is_some())
        );
        assert!(!is_cached(&h, "s3").await);
        assert_eq!(h.events.topics().len(), 1);
    }
}
