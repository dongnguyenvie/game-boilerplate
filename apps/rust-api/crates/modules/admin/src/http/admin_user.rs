//! `adminUser`: `GET /v1/admin/users/{id}`, the member detail of the console.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{AdminAuth, HttpResult, Json, Path, RequestContext};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};

use super::schemas::caller;
use super::user_sections::UserSections;
use crate::app::UseCases;

// The path of `adminUser`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct AdminUserPath {
    #[param(format = Uuid)]
    id: String,
}

// The member detail: one entry per section, by section name.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AdminUserDetail)]
pub struct AdminUserDetailBody {
    #[schema(format = Uuid)]
    id: String,
    /// Account, member, photos, subscription, activity, reports, sanctions, ban list and sessions: one entry per providing module
    #[schema(value_type = UserSections)]
    sections: BTreeMap<String, Value>,
}

#[utoipa::path(
    get,
    path = "/admin/users/{id}",
    operation_id = "adminUser",
    tag = "admin-users",
    summary = "Member detail (user:read), one section per providing module",
    security(("adminBearer" = [])),
    params(AdminUserPath),
    responses((status = 200, description = "Member detail", body = AdminUserDetailBody))
)]
pub(super) async fn admin_user(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    AdminAuth(admin): AdminAuth,
    Path(path): Path<AdminUserPath>,
) -> HttpResult<Json<AdminUserDetailBody>> {
    let d = cases.admin_user(&caller(&ctx), &admin, &path.id).await?;
    Ok(Json(AdminUserDetailBody {
        id: d.id,
        sections: d.sections,
    }))
}
