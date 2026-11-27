use rb_kernel_core::AppError;
use rb_kernel_core::enums::AdminStatus;
use serde_json::json;

use super::UseCases;
use super::audit::ACTION_ENABLE;
use crate::domain::{Account, Caller, admin_not_found};

impl UseCases {
    /// Reactivates an account and clears its lock.
    pub async fn admin_enable_account(
        &self,
        caller: &Caller,
        actor_id: &str,
        id: &str,
    ) -> Result<Account, AppError> {
        let target = self.account_target(id).await?;
        let mut tx = self.db.begin().await?;
        let updated = match self
            .staff
            .enable_account(tx.conn(), id, self.clock.now())
            .await
        {
            Ok(Some(a)) => a,
            Ok(None) => {
                let _ = tx.rollback().await;
                return Err(admin_not_found());
            }
            Err(e) => {
                let _ = tx.rollback().await;
                return Err(e.into());
            }
        };
        if let Err(e) = self
            .record_account_change(
                &mut tx,
                caller,
                actor_id,
                id,
                ACTION_ENABLE,
                Some(json!({ "status": target.status })),
                Some(json!({ "status": AdminStatus::Active.as_str() })),
            )
            .await
        {
            let _ = tx.rollback().await;
            return Err(e);
        }
        tx.commit().await?;
        Ok(updated)
    }
}
