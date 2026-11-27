use rb_infra_events::PublisherExt;
use rb_kernel_core::AppError;
use rb_kernel_db::Tx;
use rb_mod_auth_port::{SIGNED_OUT, SignedOut};

use super::UseCases;

impl UseCases {
    /// Publishes `signedOut` into the outbox on the caller's transaction: it commits or rolls back with
    /// the change that caused it.
    pub async fn publish_signed_out(
        &self,
        tx: &mut Tx<'_>,
        event: &SignedOut,
    ) -> Result<(), AppError> {
        self.events
            .publish_json(tx, SIGNED_OUT, event)
            .await
            .map_err(AppError::internal)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use rb_mod_auth_port::SignedOut;
    use std::time::Duration;

    #[tokio::test]
    async fn publish_signed_out_commits_or_rolls_back() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let event = SignedOut {
            user_id: "u1".into(),
            device_id: "d1".into(),
            session_id: "s1".into(),
        };
        let mut tx = h.cases.db.begin().await.unwrap();
        h.cases.publish_signed_out(&mut tx, &event).await.unwrap();
        tx.rollback().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(h.events.topics().is_empty());
        let mut tx = h.cases.db.begin().await.unwrap();
        h.cases.publish_signed_out(&mut tx, &event).await.unwrap();
        tx.commit().await.unwrap();
        h.until("one event", || h.events.topics() == vec!["auth.signedOut"])
            .await;
        assert_eq!(h.events.0.lock().unwrap()[0].1["userId"], "u1");
    }
}
