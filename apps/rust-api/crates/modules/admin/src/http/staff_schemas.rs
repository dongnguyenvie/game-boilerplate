//! Shapes shared by the account and audit operations: the staff account, the role choice, the
//! uuid checks and `pageInfo`.

use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::RoleName;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::schemas::invalid;
use crate::domain::Account;

// A staff account as the console lists it.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = Account)]
pub struct AccountBody {
    id: String,
    email: String,
    role: String,
    status: String,
    totp_enabled: bool,
    must_change_password: bool,
    #[schema(required = true)]
    locked_until: Option<DateTime<Utc>>,
    #[schema(required = true)]
    last_sign_in_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl From<Account> for AccountBody {
    fn from(a: Account) -> Self {
        Self {
            totp_enabled: a.totp_enabled_at.is_some(),
            id: a.id,
            email: a.email,
            role: a.role,
            status: a.status,
            must_change_password: a.must_change_password,
            locked_until: a.locked_until,
            last_sign_in_at: a.last_sign_in_at,
            created_at: a.created_at,
        }
    }
}

// The role an account can be given.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
pub enum RoleChoice {
    #[serde(rename = "moderator")]
    Moderator,
    #[serde(rename = "admin")]
    Admin,
}

impl From<RoleChoice> for RoleName {
    fn from(r: RoleChoice) -> Self {
        match r {
            RoleChoice::Moderator => RoleName::Moderator,
            RoleChoice::Admin => RoleName::Admin,
        }
    }
}

/// A 422 when `value` is not a uuid (`format: uuid`).
pub fn check_uuid(location: &str, value: &str) -> Result<(), AppError> {
    if value.parse::<uuid::Uuid>().is_err() {
        return Err(invalid(location, "expected string to be RFC 4122 uuid"));
    }
    Ok(())
}
