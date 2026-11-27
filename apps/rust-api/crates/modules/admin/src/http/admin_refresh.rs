//! `adminRefresh`: `POST /v1/admin/auth/refresh`, public, 30 per minute per IP.

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{SessionBody, caller, check_len, limited, respond};
use crate::app::{RateKey, UseCases};

// The refresh token of the session.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefreshBody {
    #[schema(min_length = 1)]
    refresh_token: String,
}

#[utoipa::path(
    post,
    path = "/admin/auth/refresh",
    operation_id = "adminRefresh",
    tag = "admin-auth",
    summary = "Rotate the refresh token (the session end does not move)",
    request_body = RefreshBody,
    responses((status = 200, description = "OK", body = SessionBody))
)]
pub(super) async fn admin_refresh(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<RefreshBody>,
) -> Response {
    if let Some(res) = limited(&cases, RateKey::Refresh, &ctx).await {
        return res;
    }
    if let Err(e) = check_len("body.refreshToken", &body.refresh_token, 1, None) {
        return HttpError(e).into_response();
    }
    let out = cases
        .admin_refresh(&caller(&ctx), &body.refresh_token)
        .await;
    respond(out.map(SessionBody::from))
}
