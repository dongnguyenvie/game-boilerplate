//! Staff permission check and audit rows of the admin operations.

use rb_kernel_core::AppError;
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_db::Tx;
use rb_kernel_http::AdminPrincipal;
use rb_mod_admin_port::{
    ACTION_PERMISSION_DENIED, ENTITY_ADMIN_ACCOUNT, StaffAction, require_permissions,
};
use serde_json::Value;

use super::UseCases;

/// The admin and the client of a staff request, for the audit log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub ip: String,
    pub user_agent: String,
    pub request_id: String,
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

impl UseCases {
    /// Refuses with 403 `PERMISSION_REQUIRED` unless the role of `admin` grants `perm`, writing
    /// the `permission_denied` row first; a failed write never changes the answer.
    pub async fn require(
        &self,
        admin: &AdminPrincipal,
        meta: &Meta,
        operation: &str,
        perm: PermissionKey,
    ) -> Result<(), AppError> {
        let Err(denied) = require_permissions(&admin.role, operation, &[perm]) else {
            return Ok(());
        };
        let write = async {
            let mut tx = self.db.begin().await?;
            let r = self
                .audit
                .record(
                    &mut tx,
                    StaffAction {
                        actor_id: admin.admin_id.clone(),
                        action: ACTION_PERMISSION_DENIED.to_owned(),
                        entity_type: ENTITY_ADMIN_ACCOUNT.to_owned(),
                        entity_id: Some(admin.admin_id.clone()),
                        after: Some(denied.after_state()),
                        request_id: non_empty(&meta.request_id),
                        ip: non_empty(&meta.ip),
                        user_agent: non_empty(&meta.user_agent),
                        ..StaffAction::default()
                    },
                )
                .await;
            match r {
                Ok(()) => tx.commit().await.map_err(AppError::from),
                Err(e) => {
                    let _ = tx.rollback().await;
                    Err(e)
                }
            }
        };
        if let Err(e) = write.await {
            tracing::warn!(error = %e, "appconfig: permission_denied audit not written");
        }
        Err(denied.error())
    }

    /// Writes the audit row of a change inside the change's transaction.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn record(
        &self,
        tx: &mut Tx<'_>,
        actor_id: &str,
        action: &str,
        entity_type: &str,
        entity_id: &str,
        before: Option<Value>,
        after: Option<Value>,
        meta: &Meta,
    ) -> Result<(), AppError> {
        self.audit
            .record(
                tx,
                StaffAction {
                    actor_id: actor_id.to_owned(),
                    action: action.to_owned(),
                    entity_type: entity_type.to_owned(),
                    entity_id: Some(entity_id.to_owned()),
                    target_user_id: None,
                    before,
                    after,
                    request_id: non_empty(&meta.request_id),
                    ip: non_empty(&meta.ip),
                    user_agent: non_empty(&meta.user_agent),
                },
            )
            .await
    }
}
