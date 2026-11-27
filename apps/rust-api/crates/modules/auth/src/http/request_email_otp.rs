//! `requestEmailOtp`: `POST /v1/auth/email-otp`, public and rate limited per hashed client address
//! (10 per 10 minutes).

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{OtpLocale, RequestOtpOutputBody, check_max, client_meta, rate_limited};
use crate::app::UseCases;

// Mails a sign-in code to the address.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestEmailOtpInput {
    #[schema(max_length = 320)]
    email: String,
    #[serde(default)]
    #[schema(inline)]
    locale: OtpLocale,
}

#[utoipa::path(
    post,
    path = "/auth/email-otp",
    operation_id = "requestEmailOtp",
    tag = "auth",
    summary = "Email a sign-in code",
    request_body = RequestEmailOtpInput,
    responses((status = 200, description = "OK", body = RequestOtpOutputBody))
)]
pub(super) async fn request_email_otp(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<RequestEmailOtpInput>,
) -> Response {
    if let Some(wait) = cases
        .public_retry_after("requestEmailOtp", &ctx.client.ip)
        .await
    {
        return rate_limited(wait);
    }
    if let Err(e) = check_max("body.email", &body.email, 320) {
        return HttpError(e).into_response();
    }
    let ip = client_meta(&ctx).ip;
    match cases
        .request_email_otp(&body.email, body.locale.into(), &ip)
        .await
    {
        Ok(c) => Json(RequestOtpOutputBody {
            challenge: c.into(),
        })
        .into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}
