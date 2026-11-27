//! `mySessions`: `GET /v1/auth/sessions`.

use std::sync::Arc;

use axum::extract::State;
use chrono::{DateTime, Utc};
use rb_kernel_http::{HttpResult, Json};
use serde::Serialize;
use utoipa::ToSchema;

use super::schemas::ConsentedMember;
use crate::app::{self, UseCases};

// One signed-in device of the member.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberSession {
    id: String,
    device_id: String,
    #[schema(required = true)]
    device_name: Option<String>,
    platform: String,
    last_used_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    is_current: bool,
}

impl From<app::MemberSession> for MemberSession {
    fn from(s: app::MemberSession) -> Self {
        Self {
            id: s.id,
            device_id: s.device_id,
            device_name: s.device_name,
            platform: s.platform,
            last_used_at: s.last_used_at,
            created_at: s.created_at,
            is_current: s.is_current,
        }
    }
}

// The response of `mySessions`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MySessionsOutputBody {
    // Nullable in the contract; the handler always sends a list (`[]` when empty).
    #[schema(required = true)]
    sessions: Option<Vec<MemberSession>>,
}

#[utoipa::path(
    get,
    path = "/auth/sessions",
    operation_id = "mySessions",
    tag = "auth",
    summary = "My signed-in devices",
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = MySessionsOutputBody))
)]
pub(super) async fn my_sessions(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
) -> HttpResult<Json<MySessionsOutputBody>> {
    let rows = cases
        .my_sessions(&member.user_id, &member.session_id)
        .await?;
    Ok(Json(MySessionsOutputBody {
        sessions: Some(rows.into_iter().map(Into::into).collect()),
    }))
}
