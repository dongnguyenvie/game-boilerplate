//! `requestEmailChange`: `POST /v1/me/email-change`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{ConsentedMember, ContactChangeOutputBody, OtpLocaleInput, invalid};
use crate::app::UseCases;

// The new address; `locale` is the code mail's language (default: mine).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestEmailChangeInput {
    #[schema(max_length = 320)]
    new_email: String,
    #[schema(inline, nullable = false)]
    locale: Option<OtpLocaleInput>,
}

#[utoipa::path(
    post,
    path = "/me/email-change",
    operation_id = "requestEmailChange",
    tag = "users",
    summary = "Send a code to a new email",
    security(("memberBearer" = [])),
    request_body = RequestEmailChangeInput,
    responses((status = 200, description = "OK", body = ContactChangeOutputBody))
)]
pub(super) async fn request_email_change(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    ctx: RequestContext,
    Json(body): Json<RequestEmailChangeInput>,
) -> HttpResult<Json<ContactChangeOutputBody>> {
    if body.new_email.chars().count() > 320 {
        return Err(invalid("body.newEmail", "expected length <= 320").into());
    }
    let r = cases
        .request_email_change(
            &member.user_id,
            &body.new_email,
            body.locale.map(Into::into),
            &ctx.client.ip,
        )
        .await?;
    Ok(Json(r.into()))
}
