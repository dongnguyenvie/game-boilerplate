//! `signOut`: `POST /v1/auth/sign-out`; no consent needed.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, MemberAuth};

use super::schemas::OkOutputBody;
use crate::app::UseCases;

#[utoipa::path(
    post,
    path = "/auth/sign-out",
    operation_id = "signOut",
    tag = "auth",
    summary = "Sign out this device",
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = OkOutputBody))
)]
pub(super) async fn sign_out(
    State(cases): State<Arc<UseCases>>,
    MemberAuth(m): MemberAuth,
) -> HttpResult<Json<OkOutputBody>> {
    cases.sign_out(&m.session_id).await?;
    Ok(Json(OkOutputBody::new(true)))
}
