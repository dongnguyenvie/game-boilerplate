//! `myIdentities`: `GET /v1/me/identities`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};
use serde::Serialize;
use utoipa::ToSchema;

use super::schemas::{ConsentedMember, MemberIdentity};
use crate::app::UseCases;

// Lists the sign-in methods, oldest first.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MyIdentitiesOutputBody {
    #[schema(nullable = true)]
    identities: Vec<MemberIdentity>,
}

#[utoipa::path(
    get,
    path = "/me/identities",
    operation_id = "myIdentities",
    tag = "users",
    summary = "My sign-in methods",
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = MyIdentitiesOutputBody))
)]
pub(super) async fn my_identities(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
) -> HttpResult<Json<MyIdentitiesOutputBody>> {
    let rows = cases.my_identities(&member.user_id).await?;
    Ok(Json(MyIdentitiesOutputBody {
        identities: rows.into_iter().map(Into::into).collect(),
    }))
}
