//! `signInWithApple`: `POST /v1/auth/apple`, public and rate limited per hashed client address (10
//! per 10 minutes).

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
use crate::app::{AppleSignIn, SignInContext, UseCases};

// The name Apple sends on the first sign-in only.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppleFullNameInput {
    #[schema(max_length = 100, nullable = false)]
    given_name: Option<String>,
    #[schema(max_length = 100, nullable = false)]
    family_name: Option<String>,
}

// An Apple identity token. rawNonce is the un-hashed nonce (the token carries its SHA-256);
// authorizationCode is exchanged so the grant can be revoked.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInWithAppleInput {
    identity_token: String,
    raw_nonce: String,
    #[schema(nullable = false)]
    full_name: Option<AppleFullNameInput>,
    #[schema(max_length = 512, nullable = false)]
    authorization_code: Option<String>,
    #[schema(nullable = false)]
    consent: Option<ConsentInput>,
    device: DeviceInput,
}

impl SignInWithAppleInput {
    /// Checks the fields and splits the use case input from the sign-in context.
    fn into_parts(self, ctx: &RequestContext) -> Result<(AppleSignIn, SignInContext), AppError> {
        let (given_name, family_name) = match self.full_name {
            Some(n) => (
                n.given_name.unwrap_or_default(),
                n.family_name.unwrap_or_default(),
            ),
            None => (String::new(), String::new()),
        };
        check_max("body.fullName.givenName", &given_name, 100)?;
        check_max("body.fullName.familyName", &family_name, 100)?;
        let authorization_code = self.authorization_code.unwrap_or_default();
        check_max("body.authorizationCode", &authorization_code, 512)?;
        let sc = sign_in_context(self.consent, self.device, ctx)?;
        let input = AppleSignIn {
            identity_token: self.identity_token,
            raw_nonce: self.raw_nonce,
            given_name,
            family_name,
            authorization_code,
        };
        Ok((input, sc))
    }
}

#[utoipa::path(
    post,
    path = "/auth/apple",
    operation_id = "signInWithApple",
    tag = "auth",
    summary = "Sign in with Apple",
    request_body = SignInWithAppleInput,
    responses((status = 200, description = "OK", body = SessionOutputBody))
)]
pub(super) async fn sign_in_with_apple(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<SignInWithAppleInput>,
) -> Response {
    if let Some(wait) = cases
        .public_retry_after("signInWithApple", &ctx.client.ip)
        .await
    {
        return rate_limited(wait);
    }
    let (input, sc) = match body.into_parts(&ctx) {
        Ok(p) => p,
        Err(e) => return HttpError(e).into_response(),
    };
    match cases.sign_in_with_apple(&input, &sc).await {
        Ok(out) => Json(SessionOutputBody::from(out)).into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}
