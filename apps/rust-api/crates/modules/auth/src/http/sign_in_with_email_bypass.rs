//! `signInWithEmailBypass`: `POST /v1/auth/email-bypass`, TEMPORARY and off unless
//! `AUTH_EMAIL_BYPASS=true` (404 otherwise). Public and rate limited per hashed client address
//! (10 per 10 minutes) like `requestEmailOtp`.

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_core::AppError;
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{
    ConsentInput, DeviceInput, SessionOutputBody, check_max, rate_limited, sign_in_context,
};
use crate::app::UseCases;

// Signs in by email alone, no code (temporary bypass).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInWithEmailBypassInput {
    #[schema(max_length = 320)]
    email: String,
    /// The current pair when absent.
    #[schema(nullable = false)]
    consent: Option<ConsentInput>,
    /// A fresh web device when absent.
    #[schema(nullable = false)]
    device: Option<DeviceInput>,
}

#[utoipa::path(
    post,
    path = "/auth/email-bypass",
    operation_id = "signInWithEmailBypass",
    tag = "auth",
    summary = "Sign in with an email alone (temporary bypass)",
    request_body = SignInWithEmailBypassInput,
    responses(
        (status = 200, description = "OK", body = SessionOutputBody),
        (status = 404, description = "AUTH_EMAIL_BYPASS is off")
    )
)]
pub(super) async fn sign_in_with_email_bypass(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<SignInWithEmailBypassInput>,
) -> Response {
    if !cases.email_bypass_enabled() {
        return HttpError(AppError::not_found("not found")).into_response();
    }
    if let Some(wait) = cases
        .public_retry_after("signInWithEmailBypass", &ctx.client.ip)
        .await
    {
        return rate_limited(wait);
    }
    if let Err(e) = check_max("body.email", &body.email, 320) {
        return HttpError(e).into_response();
    }
    let device = body.device.unwrap_or_else(|| DeviceInput {
        device_id: rb_kernel_core::ids::new_string(),
        platform: rb_mod_auth_port::schemas::DevicePlatformInput::Web,
        device_name: None,
        app_version: None,
    });
    let sc = match sign_in_context(body.consent, device, &ctx) {
        Ok(sc) => sc,
        Err(e) => return HttpError(e).into_response(),
    };
    match cases.sign_in_with_email_bypass(&body.email, sc).await {
        Ok(out) => Json(SessionOutputBody::from(out)).into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}
