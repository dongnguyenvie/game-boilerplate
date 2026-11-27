use rb_kernel_core::AppError;

use super::UseCases;
use super::audit::ACTION_TOTP_RESET;
use crate::domain::{Account, Caller, admin_not_found};

impl UseCases {
    /// Clears the authenticator and the recovery codes of an account (lost device); the admin
    /// enrols again at the next sign-in.
    pub async fn admin_reset_totp(
        &self,
        caller: &Caller,
        actor_id: &str,
        id: &str,
    ) -> Result<Account, AppError> {
        self.account_target(id).await?;
        let mut tx = self.db.begin().await?;
        let updated = match self.staff.reset_totp(tx.conn(), id, self.clock.now()).await {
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
            .record_account_change(&mut tx, caller, actor_id, id, ACTION_TOTP_RESET, None, None)
            .await
        {
            let _ = tx.rollback().await;
            return Err(e);
        }
        tx.commit().await?;
        Ok(updated)
    }
}
