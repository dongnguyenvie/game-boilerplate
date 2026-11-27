use rb_kernel_core::enums::{AdminStatus, RoleName};
use rb_kernel_core::{AppError, ids, validate};
use rb_kernel_db::map_constraint;
use serde_json::json;

use super::UseCases;
use super::audit::ACTION_CREATE;
use super::list_accounts::{email_in_use, invalid_email};
use crate::domain::{Account, Caller, new_refresh_token};

/// The result of creating an account.
#[derive(Debug, Clone, PartialEq)]
pub struct Invitation {
    pub account: Account,
    pub temporary_password: String,
    pub invite_email_queued: bool,
}

impl UseCases {
    /// Invites a staff member with a temporary password that must change at the first sign-in; a
    /// mail failure does not undo the account.
    pub async fn admin_create_account(
        &self,
        caller: &Caller,
        actor_id: &str,
        email: &str,
        role: RoleName,
    ) -> Result<Invitation, AppError> {
        let email = validate::normalize_email(email);
        if !validate::email(&email) {
            return Err(invalid_email());
        }
        let temporary: String = new_refresh_token().chars().take(24).collect();
        let hash = self.hash_password(&temporary).await?;
        let now = self.clock.now();
        let created = Account {
            id: ids::new_string(),
            email: email.clone(),
            password_hash: hash,
            must_change_password: true,
            role: role.as_str().to_owned(),
            status: AdminStatus::Active.as_str().to_owned(),
            totp_secret_enc: None,
            totp_pending_enc: None,
            totp_enabled_at: None,
            failed_attempts: 0,
            failed_window_start: None,
            locked_until: None,
            last_sign_in_at: None,
            created_at: now,
            updated_at: now,
        };
        let mut tx = self.db.begin().await?;
        if let Err(e) = self
            .staff
            .create_account(tx.conn(), &created, actor_id)
            .await
        {
            let _ = tx.rollback().await;
            return Err(map_constraint(
                e,
                &[("admin_accounts_email_key", email_in_use)],
            ));
        }
        if let Err(e) = self
            .record_account_change(
                &mut tx,
                caller,
                actor_id,
                &created.id,
                ACTION_CREATE,
                None,
                Some(json!({ "role": role.as_str() })),
            )
            .await
        {
            let _ = tx.rollback().await;
            return Err(e);
        }
        tx.commit().await?;
        let queued = match self.send_invite(&email, role.as_str(), &temporary).await {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(reason = %e, "admin_invite_not_queued");
                false
            }
        };
        Ok(Invitation {
            account: created,
            temporary_password: temporary,
            invite_email_queued: queued,
        })
    }
}
