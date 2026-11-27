//! `adminVerifyTotp`: `POST /v1/admin/auth/totp/verify`, public, 10 per minute per IP.

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_http::{HttpError, Json, RequestContext};

use super::admin_confirm_totp::CodeBody;
use super::schemas::{SessionBody, caller, limited, respond};
use crate::app::{AdminVerifyTotpInput, RateKey, UseCases};

#[utoipa::path(
    post,
    path = "/admin/auth/totp/verify",
    operation_id = "adminVerifyTotp",
    tag = "admin-auth",
    summary = "Staff sign-in, step 2: authenticator or recovery code",
    request_body = CodeBody,
    responses((status = 200, description = "OK", body = SessionBody))
)]
pub(super) async fn admin_verify_totp(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<CodeBody>,
) -> Response {
    if let Some(res) = limited(&cases, RateKey::VerifyTotp, &ctx).await {
        return res;
    }
    if let Err(e) = body.check() {
        return HttpError(e).into_response();
    }
    let input = AdminVerifyTotpInput {
        challenge_id: body.challenge_id,
        code: body.code,
    };
    let out = cases.admin_verify_totp(&caller(&ctx), input).await;
    respond(out.map(SessionBody::from))
}
