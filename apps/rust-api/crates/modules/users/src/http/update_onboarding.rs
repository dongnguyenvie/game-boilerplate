//! `updateOnboarding`: `PATCH /v1/me`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{ConsentedMember, MeOutputBody, invalid};
use crate::app::UseCases;

/// At most 100 characters on `firstName`.
const FIRST_NAME_WIRE_MAX: usize = 100;

// The body of `updateOnboarding`.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateOnboardingInput {
    #[schema(max_length = 100, nullable = false)]
    first_name: Option<String>,
}

#[utoipa::path(
    patch,
    path = "/me",
    operation_id = "updateOnboarding",
    tag = "users",
    summary = "Save the first name",
    security(("memberBearer" = [])),
    request_body = UpdateOnboardingInput,
    responses((status = 200, description = "OK", body = MeOutputBody))
)]
pub(super) async fn update_onboarding(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Json(body): Json<UpdateOnboardingInput>,
) -> HttpResult<Json<MeOutputBody>> {
    if body
        .first_name
        .as_deref()
        .is_some_and(|n| n.chars().count() > FIRST_NAME_WIRE_MAX)
    {
        return Err(invalid("body.firstName", "expected length <= 100").into());
    }
    let me = cases
        .update_onboarding(&member.user_id, body.first_name.as_deref())
        .await?;
    Ok(Json(me.into()))
}
