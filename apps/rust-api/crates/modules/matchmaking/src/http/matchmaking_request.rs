//! `matchmakingRequest`: `GET /v1/matchmaking/requests/{id}`.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, MemberAuth, Path, Query};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::schemas::MatchTicketBody;
use crate::app::UseCases;

// The query of `matchmakingRequest`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase")]
pub struct MatchmakingRequestQuery {
    /// Long poll: hold the answer while the request is `queued`, for up to this many
    /// milliseconds (capped at 5000). It answers as soon as the match forms. 0 answers at once.
    #[serde(default)]
    wait_ms: u32,
}

// The status of a request, with a fresh ticket once matched.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchmakingRequestOutputBody {
    // `queued`, `matched`, `cancelled` or `expired`.
    status: String,
    #[schema(required = true)]
    r#match: Option<MatchTicketBody>,
}

#[utoipa::path(
    get,
    path = "/matchmaking/requests/{id}",
    operation_id = "matchmakingRequest",
    tag = "matchmaking",
    summary = "Poll a matchmaking request",
    security(("memberBearer" = [])),
    params(("id" = String, Path, description = "The request id"), MatchmakingRequestQuery),
    responses((status = 200, description = "OK", body = MatchmakingRequestOutputBody))
)]
pub(super) async fn matchmaking_request(
    State(cases): State<Arc<UseCases>>,
    MemberAuth(member): MemberAuth,
    Path(id): Path<String>,
    Query(q): Query<MatchmakingRequestQuery>,
) -> HttpResult<Json<MatchmakingRequestOutputBody>> {
    let wait = Duration::from_millis(u64::from(q.wait_ms));
    let (status, ticket) = cases.poll(&member.user_id, &id, wait).await?;
    Ok(Json(MatchmakingRequestOutputBody {
        status: status.as_str().to_owned(),
        r#match: ticket.map(Into::into),
    }))
}
