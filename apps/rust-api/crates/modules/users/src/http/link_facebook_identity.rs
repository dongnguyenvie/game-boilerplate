//! `linkFacebookIdentity`: `POST /v1/me/identities/facebook`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_core::enums::FacebookTokenKind;
use rb_kernel_http::{HttpResult, Json};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{ConsentedMember, IdentityOutputBody, invalid};
use crate::app::UseCases;

// The kind of a Facebook token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
pub enum LinkFacebookTokenKind {
    #[serde(rename = "ACCESS_TOKEN")]
    AccessToken,
    #[serde(rename = "LIMITED_LOGIN")]
    LimitedLogin,
}

impl From<LinkFacebookTokenKind> for FacebookTokenKind {
    fn from(k: LinkFacebookTokenKind) -> Self {
        match k {
            LinkFacebookTokenKind::AccessToken => Self::AccessToken,
            LinkFacebookTokenKind::LimitedLogin => Self::LimitedLogin,
        }
    }
}

// A Graph access token or a Limited Login token with its nonce.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkFacebookIdentityInput {
    #[schema(max_length = 4096)]
    token: String,
    #[schema(inline)]
    kind: LinkFacebookTokenKind,
    #[schema(max_length = 128, nullable = false)]
    nonce: Option<String>,
}

#[utoipa::path(
    post,
    path = "/me/identities/facebook",
    operation_id = "linkFacebookIdentity",
    tag = "users",
    summary = "Link Facebook",
    security(("memberBearer" = [])),
    request_body = LinkFacebookIdentityInput,
    responses((status = 200, description = "OK", body = IdentityOutputBody))
)]
pub(super) async fn link_facebook_identity(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Json(body): Json<LinkFacebookIdentityInput>,
) -> HttpResult<Json<IdentityOutputBody>> {
    let nonce = body.nonce.unwrap_or_default();
    if body.token.chars().count() > 4096 {
        return Err(invalid("body.token", "expected length <= 4096").into());
    }
    if nonce.chars().count() > 128 {
        return Err(invalid("body.nonce", "expected length <= 128").into());
    }
    let i = cases
        .link_facebook_identity(&member.user_id, &body.token, body.kind.into(), &nonce)
        .await?;
    Ok(Json(i.into()))
}
