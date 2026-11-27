//! `cancelMatchmakingRequest`: `DELETE /v1/matchmaking/requests/{id}`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use rb_kernel_http::{HttpResult, MemberAuth, Path};

use crate::app::UseCases;

#[utoipa::path(
    delete,
    path = "/matchmaking/requests/{id}",
    operation_id = "cancelMatchmakingRequest",
    tag = "matchmaking",
    summary = "Leave the queue",
    security(("memberBearer" = [])),
    params(("id" = String, Path, description = "The request id")),
    responses((status = 204, description = "Cancelled"))
)]
pub(super) async fn cancel_matchmaking_request(
    State(cases): State<Arc<UseCases>>,
    MemberAuth(member): MemberAuth,
    Path(id): Path<String>,
) -> HttpResult<StatusCode> {
    cases.cancel(&member.user_id, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}
