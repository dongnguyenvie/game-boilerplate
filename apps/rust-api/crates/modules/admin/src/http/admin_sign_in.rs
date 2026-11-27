//! `adminSignIn`: `POST /v1/admin/auth/sign-in`, public, 10 per minute per IP.

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::schemas::{caller, check_email, check_len, limited, respond};
use crate::app::{RateKey, UseCases};

// Staff email and password.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SignInBody {
    #[schema(format = Email, max_length = 254)]
    email: String,
    #[schema(min_length = 1, max_length = 256)]
    password: String,
}

// The first sign-in step passed.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInResult {
    /// Always true: TOTP is mandatory
    totp_required: bool,
    /// No authenticator yet: call totp/setup then totp/confirm
    totp_setup_required: bool,
    must_change_password: bool,
    /// Five-minute token for the TOTP steps
    challenge_id: String,
}

#[utoipa::path(
    post,
    path = "/admin/auth/sign-in",
    operation_id = "adminSignIn",
    tag = "admin-auth",
    summary = "Staff sign-in, step 1: email and password",
    description = "Returns a five-minute challenge for the TOTP step (or for enrolment on the first sign-in).",
    request_body = SignInBody,
    responses((status = 200, description = "OK", body = SignInResult))
)]
pub(super) async fn admin_sign_in(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<SignInBody>,
) -> Response {
    if let Some(res) = limited(&cases, RateKey::SignIn, &ctx).await {
        return res;
    }
    let checked = check_len("body.email", &body.email, 0, Some(254))
        .and_then(|()| check_email("body.email", &body.email))
        .and_then(|()| check_len("body.password", &body.password, 1, Some(256)));
    if let Err(e) = checked {
        return HttpError(e).into_response();
    }
    let out = cases
        .admin_sign_in(&caller(&ctx), &body.email, &body.password)
        .await
        .map(|r| SignInResult {
            totp_required: true,
            totp_setup_required: r.totp_setup_required,
            must_change_password: r.must_change_password,
            challenge_id: r.challenge_id,
        });
    respond(out)
}
