//! `adminSetAccountRole`: `PUT /v1/admin/accounts/{id}/role`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_http::{AdminAuth, HttpResult, Json, Path, RequestContext};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use super::schemas::caller;
use super::staff_schemas::{AccountBody, RoleChoice, check_uuid};
use crate::app::UseCases;

// The path of `adminSetAccountRole`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct AdminSetAccountRolePath {
    #[param(format = Uuid)]
    id: String,
}

// The body of `adminSetAccountRole`.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetRoleBody {
    #[schema(inline)]
    role: RoleChoice,
}

#[utoipa::path(
    put,
    path = "/admin/accounts/{id}/role",
    operation_id = "adminSetAccountRole",
    tag = "admin-accounts",
    summary = "Change the role of an account",
    security(("adminBearer" = [])),
    params(AdminSetAccountRolePath),
    request_body = SetRoleBody,
    responses((status = 200, description = "OK", body = AccountBody))
)]
pub(super) async fn admin_set_account_role(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    AdminAuth(admin): AdminAuth,
    Path(path): Path<AdminSetAccountRolePath>,
    Json(body): Json<SetRoleBody>,
) -> HttpResult<Json<AccountBody>> {
    let caller = caller(&ctx);
    cases
        .require(
            &admin,
            &caller,
            "adminSetAccountRole",
            PermissionKey::AdminWrite,
        )
        .await?;
    check_uuid("path.id", &path.id)?;
    let account = cases
        .admin_set_account_role(&caller, &admin.admin_id, &path.id, body.role.into())
        .await?;
    Ok(Json(account.into()))
}
