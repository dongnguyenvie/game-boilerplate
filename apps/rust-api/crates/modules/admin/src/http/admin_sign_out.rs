//! `adminSignOut`: `POST /v1/admin/auth/sign-out`, also while the password must change.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, RequestContext};

use super::schemas::{OkBody, SignedIn, caller};
use crate::app::UseCases;

#[utoipa::path(
    post,
    path = "/admin/auth/sign-out",
    operation_id = "adminSignOut",
    tag = "admin-auth",
    summary = "End the current session",
    security(("adminBearer" = [])),
    responses((status = 200, description = "OK", body = OkBody))
)]
pub(super) async fn admin_sign_out(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    SignedIn(me): SignedIn,
) -> HttpResult<Json<OkBody>> {
    cases.admin_sign_out(&caller(&ctx), &me).await?;
    Ok(Json(OkBody::yes()))
}
