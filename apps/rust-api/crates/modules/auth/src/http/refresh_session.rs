//! `refreshSession`: `POST /v1/auth/sessions/refresh`, public and rate limited per hashed client
//! address (100 per 10 minutes).

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use rb_kernel_core::{AppError, ids};
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{SessionOutputBody, client_meta, invalid};
use crate::app::UseCases;

// Rotates the refresh token of the device.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefreshSessionInput {
    refresh_token: String,
    #[schema(format = Uuid)]
    device_id: String,
}

#[utoipa::path(
    post,
    path = "/auth/sessions/refresh",
    operation_id = "refreshSession",
    tag = "auth",
    summary = "Rotate the refresh token",
    request_body = RefreshSessionInput,
    responses((status = 200, description = "OK", body = SessionOutputBody))
)]
pub(super) async fn refresh_session(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    Json(body): Json<RefreshSessionInput>,
) -> Response {
    if let Some(wait) = cases.refresh_retry_after(&ctx.client.ip).await {
        return HttpError(AppError::rate_limited_for(wait)).into_response();
    }
    if !ids::valid(&body.device_id) {
        let err = invalid("body.deviceId", "expected string to be RFC 4122 uuid");
        return HttpError(err).into_response();
    }
    let meta = client_meta(&ctx);
    match cases
        .refresh_session(&body.refresh_token, &body.device_id, &meta)
        .await
    {
        Ok(out) => Json(SessionOutputBody::from(out)).into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}
