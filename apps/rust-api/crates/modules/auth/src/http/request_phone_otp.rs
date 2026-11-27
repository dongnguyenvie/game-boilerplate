//! `requestPhoneOtp`: `POST /v1/auth/phone-otp`, public and rate limited per hashed client address
//! (10 per 10 minutes).

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_core::AppError;
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::schemas::{OtpChallenge, OtpLocale, check_max, client_meta, invalid, rate_limited};
use crate::app::UseCases;

// Texts a sign-in code to the number.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestPhoneOtpInput {
    #[schema(max_length = 32)]
    phone: String,
    #[schema(min_length = 2, max_length = 2, nullable = false)]
    country: Option<String>,
    #[serde(default)]
    #[schema(inline)]
    locale: OtpLocale,
}

// The response of `requestPhoneOtp`: the challenge and the number in E.164.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestPhoneOtpOutputBody {
    challenge: OtpChallenge,
    phone: String,
}

fn check(body: &RequestPhoneOtpInput) -> Result<(), AppError> {
    check_max("body.phone", &body.phone, 32)?;
    if let Some(c) = &body.country {
        let n = c.chars().count();
        if n < 2 {
            return Err(invalid("body.country", "expected length >= 2"));
        }
        check_max("body.country", c, 2)?;
    }
    Ok(())
}

#[utoipa::path(
    post,
    path = "/auth/phone-otp",
    operation_id = "requestPhoneOtp",
    tag = "auth",
    summary = "Text a sign-in code",
    request_body = RequestPhoneOtpInput,
    responses((status = 200, description = "OK", body = RequestPhoneOtpOutputBody))
)]
pub(super) async fn request_phone_otp(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<RequestPhoneOtpInput>,
) -> Response {
    if let Some(wait) = cases
        .public_retry_after("requestPhoneOtp", &ctx.client.ip)
        .await
    {
        return rate_limited(wait);
    }
    if let Err(e) = check(&body) {
        return HttpError(e).into_response();
    }
    let ip = client_meta(&ctx).ip;
    let country = body.country.unwrap_or_default();
    let phone = match cases.parse_phone(&body.phone, &country) {
        Ok(p) => p,
        Err(e) => return HttpError(e).into_response(),
    };
    match cases
        .request_phone_otp(&phone, body.locale.into(), &ip)
        .await
    {
        Ok(challenge) => Json(RequestPhoneOtpOutputBody {
            challenge: challenge.into(),
            phone: phone.e164,
        })
        .into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}
