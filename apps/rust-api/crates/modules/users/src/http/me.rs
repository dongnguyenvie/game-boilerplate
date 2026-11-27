//! `me`: `GET /v1/me`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};

use super::schemas::{ConsentedMember, MeOutputBody};
use crate::app::UseCases;

#[utoipa::path(
    get,
    path = "/me",
    operation_id = "me",
    tag = "users",
    summary = "My account and onboarding status",
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = MeOutputBody))
)]
pub(super) async fn me(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
) -> HttpResult<Json<MeOutputBody>> {
    Ok(Json(cases.me(&member.user_id).await?.into()))
}
