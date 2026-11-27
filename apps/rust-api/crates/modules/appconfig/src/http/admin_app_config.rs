//! `adminAppConfig`: `GET /v1/admin/app-config`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_http::{AdminAuth, HttpResult, Json, RequestContext};

use super::schemas::{AdminAppConfigOutputBody, meta};
use crate::app::UseCases;

#[utoipa::path(
    get,
    path = "/admin/app-config",
    operation_id = "adminAppConfig",
    tag = "admin-appconfig",
    summary = "App settings",
    security(("adminBearer" = [])),
    responses((status = 200, description = "OK", body = AdminAppConfigOutputBody))
)]
pub(super) async fn admin_app_config(
    State(cases): State<Arc<UseCases>>,
    AdminAuth(admin): AdminAuth,
    ctx: RequestContext,
) -> HttpResult<Json<AdminAppConfigOutputBody>> {
    cases
        .require(
            &admin,
            &meta(ctx),
            "adminAppConfig",
            PermissionKey::AppConfigWrite,
        )
        .await?;
    let settings = cases.admin_app_config().await?;
    Ok(Json(AdminAppConfigOutputBody {
        app_config: settings.into(),
    }))
}
