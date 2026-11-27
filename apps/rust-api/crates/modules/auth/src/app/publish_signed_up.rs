use rb_infra_events::PublisherExt;
use rb_kernel_core::AppError;
use rb_kernel_db::Tx;
use rb_mod_auth_port::{SIGNED_UP, SignedUp};

use super::UseCases;

impl UseCases {
    /// Publishes `signedUp` into the outbox on the caller's transaction: it commits or rolls back with
    /// the change that caused it.
    pub async fn publish_signed_up(
        &self,
        tx: &mut Tx<'_>,
        event: &SignedUp,
    ) -> Result<(), AppError> {
        self.events
            .publish_json(tx, SIGNED_UP, event)
            .await
            .map_err(AppError::internal)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use rb_mod_auth_port::SignedUp;
    use std::time::Duration;

    #[tokio::test]
    async fn publish_signed_up_commits_or_rolls_back() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let event = SignedUp {
            user_id: "u1".into(),
            method: "EMAIL".into(),
        };
        let mut tx = h.cases.db.begin().await.unwrap();
        h.cases.publish_signed_up(&mut tx, &event).await.unwrap();
        tx.rollback().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(h.events.topics().is_empty());
        let mut tx = h.cases.db.begin().await.unwrap();
        h.cases.publish_signed_up(&mut tx, &event).await.unwrap();
        tx.commit().await.unwrap();
        h.until("one event", || h.events.topics() == vec!["auth.signedUp"])
            .await;
        let e = h.events.0.lock().unwrap()[0].1.clone();
        assert_eq!(
            (e["userId"].as_str(), e["method"].as_str()),
            (Some("u1"), Some("EMAIL"))
        );
    }
}
