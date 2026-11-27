//! `members`: `GET /v1/members`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::PageInput;
use rb_kernel_http::{HttpResult, Json, PageInfoBody, Query};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::schemas::{ConsentedMember, MemberCard, invalid};
use crate::app::UseCases;

/// At most 50 on `first`, at most 100 characters on `query`.
const FIRST_MAX: i64 = 50;
const QUERY_MAX: usize = 100;

// The query of `members`: first / after and an optional name filter.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MembersQuery {
    /// Page size
    #[serde(default = "default_first")]
    #[param(minimum = 1, maximum = 50, default = 20)]
    first: i64,
    /// endCursor of the previous page
    #[serde(default)]
    after: Option<String>,
    /// Keeps the members whose first name contains it
    #[serde(default)]
    #[param(max_length = 100)]
    query: Option<String>,
}

fn default_first() -> i64 {
    20
}

// The response of `members`: a page.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberDirectoryResponse {
    #[schema(nullable = true)]
    data: Vec<MemberCard>,
    page_info: PageInfoBody,
}

#[utoipa::path(
    get,
    path = "/members",
    operation_id = "members",
    tag = "users",
    summary = "Member directory",
    security(("memberBearer" = [])),
    params(MembersQuery),
    responses((status = 200, description = "OK", body = MemberDirectoryResponse))
)]
pub(super) async fn members(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Query(q): Query<MembersQuery>,
) -> HttpResult<Json<MemberDirectoryResponse>> {
    if !(1..=FIRST_MAX).contains(&q.first) {
        return Err(invalid("query.first", "expected number between 1 and 50").into());
    }
    let text = q.query.unwrap_or_default();
    if text.chars().count() > QUERY_MAX {
        return Err(invalid("query.query", "expected length <= 100").into());
    }
    let page = cases
        .members(
            &member.user_id,
            &text,
            PageInput {
                first: q.first,
                after: q.after,
            },
        )
        .await?;
    Ok(Json(MemberDirectoryResponse {
        data: page.data.into_iter().map(Into::into).collect(),
        page_info: page.page_info.into(),
    }))
}
