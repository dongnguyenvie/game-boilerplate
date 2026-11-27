use rb_infra_events::PublisherExt;
use rb_kernel_core::AppError;
use rb_kernel_db::Tx;
use rb_mod_users_port::{ONBOARDED, Onboarded};

use super::UseCases;

impl UseCases {
    /// Publishes `onboarded` into the outbox on the caller's transaction: it commits or rolls back with
    /// the change that caused it.
    pub async fn publish_onboarded(
        &self,
        tx: &mut Tx<'_>,
        event: &Onboarded,
    ) -> Result<(), AppError> {
        self.events
            .publish_json(tx, ONBOARDED, event)
            .await
            .map_err(AppError::internal)
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn publish_onboarded_outbox() {
        use crate::app::testing::outbox_count;
        use rb_kernel_core::ids;
        use rb_mod_users_port::{ONBOARDED, Onboarded};
        let Some((h, db)) = crate::app::testing::Harness::pg() else {
            return;
        };
        let (kept, dropped) = (ids::new_string(), ids::new_string());
        let mut tx = db.begin().await.unwrap();
        h.cases
            .publish_onboarded(
                &mut tx,
                &Onboarded {
                    user_id: kept.clone(),
                },
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(outbox_count(&db, ONBOARDED, &kept).await, 1);

        // The row rides the caller's transaction: a rollback takes it away.
        let mut tx = db.begin().await.unwrap();
        h.cases
            .publish_onboarded(
                &mut tx,
                &Onboarded {
                    user_id: dropped.clone(),
                },
            )
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(outbox_count(&db, ONBOARDED, &dropped).await, 0);
    }
}
