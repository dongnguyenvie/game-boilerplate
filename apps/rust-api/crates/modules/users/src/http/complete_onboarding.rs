//! `completeOnboarding`: `POST /v1/me/onboarding/complete`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};

use super::schemas::{ConsentedMember, MeOutputBody};
use crate::app::UseCases;

#[utoipa::path(
    post,
    path = "/me/onboarding/complete",
    operation_id = "completeOnboarding",
    tag = "users",
    summary = "Finish onboarding",
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = MeOutputBody))
)]
pub(super) async fn complete_onboarding(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
) -> HttpResult<Json<MeOutputBody>> {
    Ok(Json(
        cases.complete_onboarding(&member.user_id).await?.into(),
    ))
}
