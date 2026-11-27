//! `revokeSession`: `DELETE /v1/auth/sessions/{id}`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, Path};
use serde::Deserialize;
use utoipa::IntoParams;

use super::schemas::{ConsentedMember, OkOutputBody};
use crate::app::UseCases;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct RevokeSessionPath {
    id: String,
}

#[utoipa::path(
    delete,
    path = "/auth/sessions/{id}",
    operation_id = "revokeSession",
    tag = "auth",
    summary = "Sign out one of my devices",
    params(RevokeSessionPath),
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = OkOutputBody))
)]
pub(super) async fn revoke_session(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Path(path): Path<RevokeSessionPath>,
) -> HttpResult<Json<OkOutputBody>> {
    let ok = cases.revoke_session(&member.user_id, &path.id).await?;
    Ok(Json(OkOutputBody::new(ok)))
}
