use rb_infra_queue::JobResult;

use super::UseCases;
use super::purge_account::retry;
use crate::domain::jobs::RevokeAppleGrantPayload;

impl UseCases {
    /// The run of `users.revoke-apple-grant`: gives the grant back to Apple. A failure is
    /// retried with the job's backoff.
    pub async fn run_revoke_apple_grant(&self, payload: RevokeAppleGrantPayload) -> JobResult {
        self.consumers
            .accounts
            .revoke_apple_grant(&payload.refresh_token_enc, &payload.client_id)
            .await
            .map_err(retry)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn revoke_apple_grant_job() {
        use crate::domain::jobs::RevokeAppleGrantPayload;
        use rb_infra_queue::JobError;
        let h = Harness::new();
        let payload = || RevokeAppleGrantPayload {
            refresh_token_enc: "enc".into(),
            client_id: "com.example.app".into(),
        };
        h.cases.run_revoke_apple_grant(payload()).await.unwrap();
        assert_eq!(
            h.accounts.revoked_grants.lock().unwrap().as_slice(),
            [("enc".to_owned(), "com.example.app".to_owned())]
        );
        h.accounts
            .fail_revoke
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let e = h.cases.run_revoke_apple_grant(payload()).await.unwrap_err();
        assert!(matches!(e, JobError::Retry(_)), "{e:?}");
    }
}
