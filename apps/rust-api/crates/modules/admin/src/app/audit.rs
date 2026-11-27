//! Audit of staff actions: the account changes of this module, the `permission_denied` row of a
//! refused call, and the [`AuditProvider`] other modules record their staff actions with.

use std::sync::Arc;

use async_trait::async_trait;
use rb_infra_audit::{AuditEvent, AuditWriter};
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_core::{AppError, Clock, ids};
use rb_kernel_db::Tx;
use rb_kernel_http::AdminPrincipal;
use rb_mod_admin_port::{ACTION_PERMISSION_DENIED, StaffAction, require_permissions};
use serde_json::Value;

use super::UseCases;
use crate::domain::{Caller, ENTITY_ADMIN_ACCOUNT, non_empty};

/// Audit actions of the staff account changes.
pub const ACTION_CREATE: &str = "admin.create";
pub const ACTION_ROLE_SET: &str = "admin.role_set";
pub const ACTION_DISABLE: &str = "admin.disable";
pub const ACTION_ENABLE: &str = "admin.enable";
pub const ACTION_TOTP_RESET: &str = "admin.totp_reset";

/// Records staff actions in `admin_audit_events` inside the caller's transaction, so the change and
/// its row commit together and a failed write fails the change. A port crate holds DTOs
/// only, so the trait lives here; another module declares the part it needs in its own
/// `app` and an adapter in `rb_app` forwards to this one.
#[async_trait]
pub trait AuditProvider: Send + Sync {
    async fn record(&self, tx: &mut Tx<'_>, action: StaffAction) -> Result<(), AppError>;
}

/// Writes [`StaffAction`]s through the shared audit writer; the provider of every module.
pub struct AuditRecorder {
    writer: Arc<dyn AuditWriter>,
    clock: Arc<dyn Clock>,
}

impl AuditRecorder {
    pub fn new(writer: Arc<dyn AuditWriter>, clock: Arc<dyn Clock>) -> Self {
        Self { writer, clock }
    }
}

fn uuid_of(s: &str) -> Option<uuid::Uuid> {
    s.parse().ok()
}

#[async_trait]
impl AuditProvider for AuditRecorder {
    async fn record(&self, tx: &mut Tx<'_>, a: StaffAction) -> Result<(), AppError> {
        let event = AuditEvent {
            id: Some(ids::new()),
            actor_id: uuid_of(&a.actor_id),
            action: a.action.clone(),
            entity_type: a.entity_type,
            entity_id: a.entity_id,
            target_user_id: a.target_user_id.as_deref().and_then(uuid_of),
            request_id: a.request_id,
            before_state: a.before,
            after_state: a.after,
            actor_ip: a.ip,
            user_agent: a.user_agent,
            created_at: Some(self.clock.now()),
        };
        self.writer.write(tx, event).await.map_err(|e| {
            tracing::error!(action = %a.action, error = %e, "admin audit write failed");
            AppError::internal(e)
        })
    }
}

impl UseCases {
    /// The provider other modules record staff actions with.
    pub fn audit_provider(&self) -> Arc<dyn AuditProvider> {
        self.recorder.clone()
    }

    /// Writes the audit row of an account change inside the change's transaction; an error fails
    /// the change.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn record_account_change(
        &self,
        tx: &mut Tx<'_>,
        caller: &Caller,
        actor_id: &str,
        target: &str,
        action: &'static str,
        before: Option<Value>,
        after: Option<Value>,
    ) -> Result<(), AppError> {
        self.recorder
            .record(
                tx,
                StaffAction {
                    actor_id: actor_id.to_owned(),
                    action: action.to_owned(),
                    entity_type: ENTITY_ADMIN_ACCOUNT.to_owned(),
                    entity_id: Some(target.to_owned()),
                    target_user_id: None,
                    before,
                    after,
                    request_id: non_empty(&caller.request_id),
                    ip: non_empty(&caller.ip),
                    user_agent: non_empty(&caller.user_agent),
                },
            )
            .await
    }

    /// Refuses with 403 `PERMISSION_REQUIRED` unless the role of `admin` grants `perm`, and writes
    /// the `permission_denied` row first; a failed write never changes the answer.
    pub async fn require(
        &self,
        admin: &AdminPrincipal,
        caller: &Caller,
        operation: &str,
        perm: PermissionKey,
    ) -> Result<(), AppError> {
        let Err(denied) = require_permissions(&admin.role, operation, &[perm]) else {
            return Ok(());
        };
        let write = async {
            let mut tx = self.db.begin().await?;
            let r = self
                .recorder
                .record(
                    &mut tx,
                    StaffAction {
                        actor_id: admin.admin_id.clone(),
                        action: ACTION_PERMISSION_DENIED.to_owned(),
                        entity_type: ENTITY_ADMIN_ACCOUNT.to_owned(),
                        entity_id: Some(admin.admin_id.clone()),
                        after: Some(denied.after_state()),
                        request_id: non_empty(&caller.request_id),
                        ip: non_empty(&caller.ip),
                        user_agent: non_empty(&caller.user_agent),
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
            tracing::warn!(error = %e, "admin: permission_denied audit not written");
        }
        Err(denied.error())
    }
}
