//! `linkAppleIdentity`: `POST /v1/me/identities/apple`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{ConsentedMember, IdentityOutputBody, invalid};
use crate::app::UseCases;

// An Apple identity token.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkAppleIdentityInput {
    identity_token: String,
    raw_nonce: String,
    #[schema(max_length = 512, nullable = false)]
    authorization_code: Option<String>,
}

#[utoipa::path(
    post,
    path = "/me/identities/apple",
    operation_id = "linkAppleIdentity",
    tag = "users",
    summary = "Link Apple",
    security(("memberBearer" = [])),
    request_body = LinkAppleIdentityInput,
    responses((status = 200, description = "OK", body = IdentityOutputBody))
)]
pub(super) async fn link_apple_identity(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Json(body): Json<LinkAppleIdentityInput>,
) -> HttpResult<Json<IdentityOutputBody>> {
    let code = body.authorization_code.unwrap_or_default();
    if code.chars().count() > 512 {
        return Err(invalid("body.authorizationCode", "expected length <= 512").into());
    }
    let i = cases
        .link_apple_identity(
            &member.user_id,
            &body.identity_token,
            &body.raw_nonce,
            &code,
        )
        .await?;
    Ok(Json(i.into()))
}
