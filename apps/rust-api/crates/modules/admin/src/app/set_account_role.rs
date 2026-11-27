use rb_kernel_core::AppError;
use rb_kernel_core::enums::RoleName;
use serde_json::json;

use super::UseCases;
use super::audit::ACTION_ROLE_SET;
use super::list_accounts::self_change;
use crate::domain::{Account, Caller, admin_not_found};

impl UseCases {
    /// Changes a role: nobody changes their own, and the last active admin cannot be demoted.
    pub async fn admin_set_account_role(
        &self,
        caller: &Caller,
        actor_id: &str,
        id: &str,
        role: RoleName,
    ) -> Result<Account, AppError> {
        if actor_id == id {
            return Err(self_change());
        }
        let target = self.account_target(id).await?;
        if target.role == RoleName::Admin.as_str() && role != RoleName::Admin {
            self.assert_other_active_admin(id).await?;
        }
        let mut tx = self.db.begin().await?;
        let updated = match self
            .staff
            .set_role(tx.conn(), id, role.as_str(), self.clock.now())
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
                ACTION_ROLE_SET,
                Some(json!({ "role": target.role })),
                Some(json!({ "role": role.as_str() })),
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
