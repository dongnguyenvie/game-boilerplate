//! `adminResetTotp`: `POST /v1/admin/accounts/{id}/reset-totp`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_http::{AdminAuth, HttpResult, Json, Path, RequestContext};
use serde::Deserialize;
use utoipa::IntoParams;

use super::schemas::caller;
use super::staff_schemas::{AccountBody, check_uuid};
use crate::app::UseCases;

// The path of `adminResetTotp`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct AdminResetTotpPath {
    #[param(format = Uuid)]
    id: String,
}

#[utoipa::path(
    post,
    path = "/admin/accounts/{id}/reset-totp",
    operation_id = "adminResetTotp",
    tag = "admin-accounts",
    summary = "Clear the authenticator of an account (lost device)",
    security(("adminBearer" = [])),
    params(AdminResetTotpPath),
    responses((status = 200, description = "OK", body = AccountBody))
)]
pub(super) async fn admin_reset_totp(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    AdminAuth(admin): AdminAuth,
    Path(path): Path<AdminResetTotpPath>,
) -> HttpResult<Json<AccountBody>> {
    let caller = caller(&ctx);
    cases
        .require(&admin, &caller, "adminResetTotp", PermissionKey::AdminWrite)
        .await?;
    check_uuid("path.id", &path.id)?;
    let account = cases
        .admin_reset_totp(&caller, &admin.admin_id, &path.id)
        .await?;
    Ok(Json(account.into()))
}
