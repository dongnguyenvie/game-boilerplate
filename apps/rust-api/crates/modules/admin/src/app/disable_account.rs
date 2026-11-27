use rb_kernel_core::AppError;
use rb_kernel_core::enums::{AdminStatus, RoleName};
use serde_json::json;

use super::UseCases;
use super::audit::ACTION_DISABLE;
use super::list_accounts::self_change;
use crate::domain::{Account, Caller, admin_not_found};

impl UseCases {
    /// Disables an account and ends its sessions at once; nobody disables themselves and the last
    /// active admin stays.
    pub async fn admin_disable_account(
        &self,
        caller: &Caller,
        actor_id: &str,
        id: &str,
    ) -> Result<Account, AppError> {
        if actor_id == id {
            return Err(self_change());
        }
        let target = self.account_target(id).await?;
        if target.role == RoleName::Admin.as_str() && target.active() {
            self.assert_other_active_admin(id).await?;
        }
        let mut tx = self.db.begin().await?;
        let updated = match self
            .staff
            .disable_account(tx.conn(), id, self.clock.now())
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
                ACTION_DISABLE,
                Some(json!({ "status": target.status })),
                Some(json!({ "status": AdminStatus::Disabled.as_str() })),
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
