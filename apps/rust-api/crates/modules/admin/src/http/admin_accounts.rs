//! `adminAccounts`: `GET /v1/admin/accounts`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_http::{AdminAuth, HttpResult, Json, RequestContext};
use serde::Serialize;
use utoipa::ToSchema;

use super::schemas::caller;
use super::staff_schemas::AccountBody;
use crate::app::UseCases;

// The response of `adminAccounts`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AccountsOutput {
    #[schema(nullable = true)]
    accounts: Vec<AccountBody>,
}

#[utoipa::path(
    get,
    path = "/admin/accounts",
    operation_id = "adminAccounts",
    tag = "admin-accounts",
    summary = "Staff accounts",
    security(("adminBearer" = [])),
    responses((status = 200, description = "OK", body = AccountsOutput))
)]
pub(super) async fn admin_accounts(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    AdminAuth(admin): AdminAuth,
) -> HttpResult<Json<AccountsOutput>> {
    cases
        .require(
            &admin,
            &caller(&ctx),
            "adminAccounts",
            PermissionKey::AdminWrite,
        )
        .await?;
    let rows = cases.list_accounts().await?;
    Ok(Json(AccountsOutput {
        accounts: rows.into_iter().map(Into::into).collect(),
    }))
}
