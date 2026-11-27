use rb_kernel_core::AppError;

use super::UseCases;
use super::shared::Audit;
use crate::domain::{
    ACTION_PASSWORD_CHANGE, Caller, FailureStep, StaffToken, admin_not_found, strong_password,
    weak_password,
};

/// What `adminChangePassword` takes.
#[derive(Debug, Clone, PartialEq)]
pub struct AdminChangePasswordInput {
    pub current_password: String,
    pub new_password: String,
}

impl UseCases {
    /// Replaces the password of the signed-in account and ends every other session. A
    /// wrong current password counts as a failed sign-in.
    pub async fn admin_change_password(
        &self,
        caller: &Caller,
        me: &StaffToken,
        input: AdminChangePasswordInput,
    ) -> Result<(), AppError> {
        let Some(admin) = self.repo.account(self.db.conn(), &me.admin_id).await? else {
            return Err(admin_not_found());
        };
        if !self
            .verify_password(&input.current_password, &admin.password_hash)
            .await?
        {
            return Err(self
                .register_failure(caller, &admin, FailureStep::Password)
                .await);
        }
        if !strong_password(&input.new_password) {
            return Err(weak_password());
        }
        let hash = self.hash_password(&input.new_password).await?;
        let mut tx = self.db.begin().await?;
        if let Err(e) = self
            .repo
            .change_password(
                tx.conn(),
                &admin.id,
                &me.session_id,
                &hash,
                self.clock.now(),
            )
            .await
        {
            let _ = tx.rollback().await;
            return Err(e.into());
        }
        tx.commit().await?;
        let _ = self
            .record_audit(
                caller,
                Audit {
                    action: ACTION_PASSWORD_CHANGE,
                    actor_id: Some(admin.id.clone()),
                    entity_id: Some(admin.id.clone()),
                    after_state: None,
                },
            )
            .await;
        Ok(())
    }
}
