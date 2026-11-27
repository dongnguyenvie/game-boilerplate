//! `createMatchmakingRequest`: `POST /v1/matchmaking/requests`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use rb_kernel_http::{HttpResult, Json, MemberAuth};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::schemas::MatchTicketBody;
use crate::app::UseCases;

// The queue to join.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMatchmakingRequestInput {
    // `arena8`, `arena8-sync`, `open` (and `duel-dev` outside production).
    mode: String,
    #[schema(nullable = false)]
    region: Option<String>,
}

// The queued request; matched at once, with its ticket, in the `open` mode.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMatchmakingRequestOutputBody {
    request_id: String,
    // `queued`, or `matched` (the `open` mode).
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    r#match: Option<MatchTicketBody>,
}

#[utoipa::path(
    post,
    path = "/matchmaking/requests",
    operation_id = "createMatchmakingRequest",
    tag = "matchmaking",
    summary = "Join a matchmaking queue",
    security(("memberBearer" = [])),
    request_body = CreateMatchmakingRequestInput,
    responses((status = 202, description = "Queued", body = CreateMatchmakingRequestOutputBody))
)]
pub(super) async fn create_matchmaking_request(
    State(cases): State<Arc<UseCases>>,
    MemberAuth(member): MemberAuth,
    Json(body): Json<CreateMatchmakingRequestInput>,
) -> HttpResult<(StatusCode, Json<CreateMatchmakingRequestOutputBody>)> {
    let e = cases
        .enqueue(&member.user_id, &body.mode, body.region.as_deref())
        .await?;
    let status = if e.ticket.is_some() {
        "matched"
    } else {
        "queued"
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(CreateMatchmakingRequestOutputBody {
            request_id: e.id.hyphenated().to_string(),
            status: status.to_owned(),
            r#match: e.ticket.map(Into::into),
        }),
    ))
}
