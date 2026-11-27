//! `rejoinMatch`: `POST /v1/matchmaking/matches/{match_id}/ticket`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, MemberAuth, Path};

use super::schemas::MatchTicketBody;
use crate::app::UseCases;

#[utoipa::path(
    post,
    path = "/matchmaking/matches/{match_id}/ticket",
    operation_id = "rejoinMatch",
    tag = "matchmaking",
    summary = "A new ticket for a live match",
    security(("memberBearer" = [])),
    params(("match_id" = String, Path, description = "The match id")),
    responses((status = 200, description = "OK", body = MatchTicketBody))
)]
pub(super) async fn rejoin_match(
    State(cases): State<Arc<UseCases>>,
    MemberAuth(member): MemberAuth,
    Path(match_id): Path<String>,
) -> HttpResult<Json<MatchTicketBody>> {
    let t = cases.rejoin(&member.user_id, &match_id).await?;
    Ok(Json(t.into()))
}
