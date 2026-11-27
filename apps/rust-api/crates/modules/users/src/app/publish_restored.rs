use rb_infra_events::PublisherExt;
use rb_kernel_core::AppError;
use rb_kernel_db::Tx;
use rb_mod_users_port::{RESTORED, Restored};

use super::UseCases;

impl UseCases {
    /// Publishes `restored` into the outbox on the caller's transaction: it commits or rolls back with
    /// the change that caused it.
    pub async fn publish_restored(
        &self,
        tx: &mut Tx<'_>,
        event: &Restored,
    ) -> Result<(), AppError> {
        self.events
            .publish_json(tx, RESTORED, event)
            .await
            .map_err(AppError::internal)
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn publish_restored_outbox() {
        use crate::app::testing::outbox_count;
        use rb_kernel_core::ids;
        use rb_mod_users_port::{RESTORED, Restored};
        let Some((h, db)) = crate::app::testing::Harness::pg() else {
            return;
        };
        let (kept, dropped) = (ids::new_string(), ids::new_string());
        let mut tx = db.begin().await.unwrap();
        h.cases
            .publish_restored(
                &mut tx,
                &Restored {
                    user_id: kept.clone(),
                },
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(outbox_count(&db, RESTORED, &kept).await, 1);

        // The row rides the caller's transaction: a rollback takes it away.
        let mut tx = db.begin().await.unwrap();
        h.cases
            .publish_restored(
                &mut tx,
                &Restored {
                    user_id: dropped.clone(),
                },
            )
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(outbox_count(&db, RESTORED, &dropped).await, 0);
    }
}
