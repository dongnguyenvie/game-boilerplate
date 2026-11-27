//! `rb_mod_admin_port`: the staff RBAC table and the permission check every admin handler runs.
//!
//! The table is the only source of staff authority: a role grants a fixed list of
//! [`PermissionKey`]s and admin is a strict superset of moderator. A handler of another module
//! takes `AdminAuth`, then calls [`require_permissions`] with its `operationId`; on a
//! refusal it writes the [`Denied::after_state`] row (action [`ACTION_PERMISSION_DENIED`], entity
//! [`ENTITY_ADMIN_ACCOUNT`]) through its audit writer and answers the error.

use rb_kernel_core::enums::{PermissionKey, RoleName};
use rb_kernel_core::{AppError, codes};

/// Audit action of a refused staff call.
pub const ACTION_PERMISSION_DENIED: &str = "permission_denied";
/// Audit entity type of staff accounts.
pub const ENTITY_ADMIN_ACCOUNT: &str = "AdminAccount";

const MODERATOR: &[PermissionKey] = &[PermissionKey::UserRead, PermissionKey::MetricsRead];

const ADMIN: &[PermissionKey] = &[
    PermissionKey::UserRead,
    PermissionKey::MetricsRead,
    PermissionKey::UserReadPrivate,
    PermissionKey::AuditRead,
    PermissionKey::AppConfigWrite,
    PermissionKey::AdminWrite,
];

/// The role of a stored name; `None` for an unknown one (which grants nothing).
pub fn role(name: &str) -> Option<RoleName> {
    RoleName::ALL.iter().copied().find(|r| r.as_str() == name)
}

/// The permissions `role` grants, in a fixed order.
pub fn role_permissions(role: RoleName) -> &'static [PermissionKey] {
    match role {
        RoleName::Moderator => MODERATOR,
        RoleName::Admin => ADMIN,
    }
}

/// The permissions of a stored role name, as strings (the `permissions` of `adminMe`).
pub fn permission_names(role_name: &str) -> Vec<String> {
    role(role_name)
        .map(role_permissions)
        .unwrap_or_default()
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect()
}

/// Whether the stored role name grants `perm`.
pub fn grants(role_name: &str, perm: PermissionKey) -> bool {
    role(role_name).is_some_and(|r| role_permissions(r).contains(&perm))
}

/// A refused staff call: what the caller audits before answering [`Denied::error`].
#[derive(Debug, Clone, PartialEq)]
pub struct Denied {
    pub operation: String,
    pub required: Vec<String>,
}

impl Denied {
    /// The `after_state` of the `permission_denied` audit row.
    pub fn after_state(&self) -> serde_json::Value {
        serde_json::json!({ "operation": self.operation, "required": self.required })
    }

    /// 403 `PERMISSION_REQUIRED`.
    pub fn error(&self) -> AppError {
        AppError::forbidden(codes::PERMISSION_REQUIRED, "")
    }
}

/// Ok when `role_name` grants every one of `perms`, otherwise the [`Denied`] to audit (every
/// permission is required).
pub fn require_permissions(
    role_name: &str,
    operation: &str,
    perms: &[PermissionKey],
) -> Result<(), Denied> {
    if perms.iter().all(|p| grants(role_name, *p)) {
        return Ok(());
    }
    Err(Denied {
        operation: operation.to_owned(),
        required: perms.iter().map(|p| p.as_str().to_owned()).collect(),
    })
}

/// A staff action for `rb_mod_admin`'s `AuditProvider` to record in the audit log. The actor is
/// the signed-in staff account.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaffAction {
    /// The staff account that acted (uuid text).
    pub actor_id: String,
    /// An action value such as `user.ban`.
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<String>,
    /// The member the action is about (uuid text), when there is one.
    pub target_user_id: Option<String>,
    pub before: Option<serde_json::Value>,
    pub after: Option<serde_json::Value>,
    pub request_id: Option<String>,
    /// Raw; hashed before it is stored.
    pub ip: Option<String>,
    /// Raw; hashed before it is stored.
    pub user_agent: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rb_kernel_core::enums::{PermissionKey as P, RoleName};

    const MODERATOR_KEYS: [P; 2] = [P::UserRead, P::MetricsRead];
    const ADMIN_EXTRA: [P; 4] = [
        P::UserReadPrivate,
        P::AuditRead,
        P::AppConfigWrite,
        P::AdminWrite,
    ];

    #[test]
    fn rbac_table() {
        assert_eq!(role_permissions(RoleName::Moderator), MODERATOR_KEYS);
        let mut admin = MODERATOR_KEYS.to_vec();
        admin.extend(ADMIN_EXTRA);
        assert_eq!(role_permissions(RoleName::Admin), admin.as_slice());
        for p in role_permissions(RoleName::Moderator) {
            assert!(role_permissions(RoleName::Admin).contains(p));
        }
        assert!(
            role_permissions(RoleName::Admin).len() > role_permissions(RoleName::Moderator).len()
        );
        // every permission is granted to admin
        assert!(
            P::ALL
                .iter()
                .all(|p| role_permissions(RoleName::Admin).contains(p))
        );
    }

    #[test]
    fn require_permissions_rules() {
        assert!(require_permissions("admin", "op", &[P::AuditRead, P::AdminWrite]).is_ok());
        assert!(require_permissions("moderator", "op", &[P::UserRead, P::MetricsRead]).is_ok());
        let d = require_permissions("moderator", "adminAuditLog", &[P::AuditRead]).unwrap_err();
        assert_eq!(d.operation, "adminAuditLog");
        assert_eq!(d.required, vec!["audit:read".to_owned()]);
        assert_eq!(d.error().code(), "PERMISSION_REQUIRED");
        // every permission is required
        assert!(require_permissions("moderator", "op", &[P::UserRead, P::AuditRead]).is_err());
        // an unknown role grants nothing
        assert!(require_permissions("owner", "op", &[P::UserRead]).is_err());
        assert!(permission_names("owner").is_empty());
        assert_eq!(d.after_state()["operation"], "adminAuditLog");
    }
}
