//! `signInWithGoogle`: `POST /v1/auth/google`, public and rate limited per hashed client address
//! (10 per 10 minutes).

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{ConsentInput, DeviceInput, SessionOutputBody, rate_limited, sign_in_context};
use crate::app::UseCases;

// A Google id token.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInWithGoogleInput {
    id_token: String,
    #[schema(nullable = false)]
    consent: Option<ConsentInput>,
    device: DeviceInput,
}

#[utoipa::path(
    post,
    path = "/auth/google",
    operation_id = "signInWithGoogle",
    tag = "auth",
    summary = "Sign in with Google",
    request_body = SignInWithGoogleInput,
    responses((status = 200, description = "OK", body = SessionOutputBody))
)]
pub(super) async fn sign_in_with_google(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<SignInWithGoogleInput>,
) -> Response {
    if let Some(wait) = cases
        .public_retry_after("signInWithGoogle", &ctx.client.ip)
        .await
    {
        return rate_limited(wait);
    }
    let sc = match sign_in_context(body.consent, body.device, &ctx) {
        Ok(sc) => sc,
        Err(e) => return HttpError(e).into_response(),
    };
    match cases.sign_in_with_google(&body.id_token, &sc).await {
        Ok(out) => Json(SessionOutputBody::from(out)).into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}
