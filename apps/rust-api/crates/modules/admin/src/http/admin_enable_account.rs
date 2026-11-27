//! `adminEnableAccount`: `POST /v1/admin/accounts/{id}/enable`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_http::{AdminAuth, HttpResult, Json, Path, RequestContext};
use serde::Deserialize;
use utoipa::IntoParams;

use super::schemas::caller;
use super::staff_schemas::{AccountBody, check_uuid};
use crate::app::UseCases;

// The path of `adminEnableAccount`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct AdminEnableAccountPath {
    #[param(format = Uuid)]
    id: String,
}

#[utoipa::path(
    post,
    path = "/admin/accounts/{id}/enable",
    operation_id = "adminEnableAccount",
    tag = "admin-accounts",
    summary = "Enable a disabled account",
    security(("adminBearer" = [])),
    params(AdminEnableAccountPath),
    responses((status = 200, description = "OK", body = AccountBody))
)]
pub(super) async fn admin_enable_account(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    AdminAuth(admin): AdminAuth,
    Path(path): Path<AdminEnableAccountPath>,
) -> HttpResult<Json<AccountBody>> {
    let caller = caller(&ctx);
    cases
        .require(
            &admin,
            &caller,
            "adminEnableAccount",
            PermissionKey::AdminWrite,
        )
        .await?;
    check_uuid("path.id", &path.id)?;
    let account = cases
        .admin_enable_account(&caller, &admin.admin_id, &path.id)
        .await?;
    Ok(Json(account.into()))
}
