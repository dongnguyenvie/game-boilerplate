//! `unlinkIdentity`: `DELETE /v1/me/identities/{id}`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::ids;
use rb_kernel_http::{HttpResult, Json, OkOutputBody, Path};
use serde::Deserialize;
use utoipa::IntoParams;

use super::schemas::{ConsentedMember, invalid};
use crate::app::UseCases;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct UnlinkIdentityPath {
    #[param(format = Uuid)]
    id: String,
}

#[utoipa::path(
    delete,
    path = "/me/identities/{id}",
    operation_id = "unlinkIdentity",
    tag = "users",
    summary = "Unlink a sign-in method",
    params(UnlinkIdentityPath),
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = OkOutputBody))
)]
pub(super) async fn unlink_identity(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Path(path): Path<UnlinkIdentityPath>,
) -> HttpResult<Json<OkOutputBody>> {
    if !ids::valid(&path.id) {
        return Err(invalid("path.id", "expected string to be RFC 4122 uuid").into());
    }
    cases.unlink_identity(&member.user_id, &path.id).await?;
    Ok(Json(OkOutputBody::new(true)))
}
