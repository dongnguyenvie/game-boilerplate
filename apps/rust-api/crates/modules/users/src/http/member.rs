//! `member`: `GET /v1/members/{memberId}`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, Path};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::schemas::{ConsentedMember, MemberCard};
use crate::app::UseCases;

// The path of `member`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
#[serde(rename_all = "camelCase")]
pub struct MemberPath {
    member_id: String,
}

// The response of `member`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberOutputBody {
    member: MemberCard,
}

#[utoipa::path(
    get,
    path = "/members/{memberId}",
    operation_id = "member",
    tag = "users",
    summary = "One member of the directory",
    security(("memberBearer" = [])),
    params(MemberPath),
    responses((status = 200, description = "OK", body = MemberOutputBody))
)]
pub(super) async fn member(
    State(cases): State<Arc<UseCases>>,
    _viewer: ConsentedMember,
    Path(path): Path<MemberPath>,
) -> HttpResult<Json<MemberOutputBody>> {
    let row = cases.member(&path.member_id).await?;
    Ok(Json(MemberOutputBody { member: row.into() }))
}
