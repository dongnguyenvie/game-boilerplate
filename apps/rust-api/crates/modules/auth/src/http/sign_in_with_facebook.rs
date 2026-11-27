//! `signInWithFacebook`: `POST /v1/auth/facebook`, public and rate limited per hashed client
//! address (10 per 10 minutes).

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_core::enums::FacebookTokenKind;
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{
    ConsentInput, DeviceInput, SessionOutputBody, check_max, rate_limited, sign_in_context,
};
use crate::app::UseCases;

// The kind of a Facebook token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
pub enum FacebookTokenKindInput {
    #[serde(rename = "ACCESS_TOKEN")]
    AccessToken,
    #[serde(rename = "LIMITED_LOGIN")]
    LimitedLogin,
}

impl From<FacebookTokenKindInput> for FacebookTokenKind {
    fn from(k: FacebookTokenKindInput) -> Self {
        match k {
            FacebookTokenKindInput::AccessToken => Self::AccessToken,
            FacebookTokenKindInput::LimitedLogin => Self::LimitedLogin,
        }
    }
}

// A Graph access token (Android, web) or a Limited Login OIDC token (iOS, with the raw nonce passed
// to the login call).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInWithFacebookInput {
    #[schema(max_length = 4096)]
    token: String,
    #[schema(inline)]
    kind: FacebookTokenKindInput,
    #[schema(max_length = 128, nullable = false)]
    nonce: Option<String>,
    #[schema(nullable = false)]
    consent: Option<ConsentInput>,
    device: DeviceInput,
}

#[utoipa::path(
    post,
    path = "/auth/facebook",
    operation_id = "signInWithFacebook",
    tag = "auth",
    summary = "Sign in with Facebook",
    request_body = SignInWithFacebookInput,
    responses((status = 200, description = "OK", body = SessionOutputBody))
)]
pub(super) async fn sign_in_with_facebook(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<SignInWithFacebookInput>,
) -> Response {
    if let Some(wait) = cases
        .public_retry_after("signInWithFacebook", &ctx.client.ip)
        .await
    {
        return rate_limited(wait);
    }
    let nonce = body.nonce.unwrap_or_default();
    let checked = check_max("body.token", &body.token, 4096)
        .and_then(|()| check_max("body.nonce", &nonce, 128))
        .and_then(|()| sign_in_context(body.consent, body.device, &ctx));
    let sc = match checked {
        Ok(sc) => sc,
        Err(e) => return HttpError(e).into_response(),
    };
    match cases
        .sign_in_with_facebook(&body.token, body.kind.into(), &nonce, &sc)
        .await
    {
        Ok(out) => Json(SessionOutputBody::from(out)).into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}
