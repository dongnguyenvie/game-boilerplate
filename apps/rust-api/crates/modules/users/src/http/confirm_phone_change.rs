//! `confirmPhoneChange`: `POST /v1/me/phone-change/confirm`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};
use serde::Serialize;
use utoipa::ToSchema;

use super::schemas::{ConfirmCodeInput, ConsentedMember};
use crate::app::UseCases;

// The new number in E.164.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfirmPhoneChangeOutputBody {
    phone: String,
}

#[utoipa::path(
    post,
    path = "/me/phone-change/confirm",
    operation_id = "confirmPhoneChange",
    tag = "users",
    summary = "Confirm the new phone number",
    security(("memberBearer" = [])),
    request_body = ConfirmCodeInput,
    responses((status = 200, description = "OK", body = ConfirmPhoneChangeOutputBody))
)]
pub(super) async fn confirm_phone_change(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Json(body): Json<ConfirmCodeInput>,
) -> HttpResult<Json<ConfirmPhoneChangeOutputBody>> {
    let code = body.checked()?;
    let phone = cases.confirm_phone_change(&member.user_id, &code).await?;
    Ok(Json(ConfirmPhoneChangeOutputBody { phone }))
}
