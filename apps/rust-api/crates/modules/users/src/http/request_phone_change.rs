//! `requestPhoneChange`: `POST /v1/me/phone-change`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{ConsentedMember, ContactChangeOutputBody, OtpLocaleInput, invalid};
use crate::app::UseCases;

// The new number; `country` is used when it has no `+`.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestPhoneChangeInput {
    #[schema(max_length = 32)]
    new_phone: String,
    #[schema(min_length = 2, max_length = 2, nullable = false)]
    country: Option<String>,
    #[schema(inline, nullable = false)]
    locale: Option<OtpLocaleInput>,
}

#[utoipa::path(
    post,
    path = "/me/phone-change",
    operation_id = "requestPhoneChange",
    tag = "users",
    summary = "Send a code to a new phone number",
    security(("memberBearer" = [])),
    request_body = RequestPhoneChangeInput,
    responses((status = 200, description = "OK", body = ContactChangeOutputBody))
)]
pub(super) async fn request_phone_change(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    ctx: RequestContext,
    Json(body): Json<RequestPhoneChangeInput>,
) -> HttpResult<Json<ContactChangeOutputBody>> {
    if body.new_phone.chars().count() > 32 {
        return Err(invalid("body.newPhone", "expected length <= 32").into());
    }
    let country = body.country.unwrap_or_default();
    if !country.is_empty() && country.chars().count() != 2 {
        return Err(invalid("body.country", "expected length 2").into());
    }
    let r = cases
        .request_phone_change(
            &member.user_id,
            &body.new_phone,
            &country,
            body.locale.map(Into::into),
            &ctx.client.ip,
        )
        .await?;
    Ok(Json(r.into()))
}
