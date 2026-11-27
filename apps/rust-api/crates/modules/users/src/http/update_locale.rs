//! `updateLocale`: `PUT /v1/me/locale`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};
use serde::Deserialize;
use utoipa::ToSchema;

use super::schemas::{ConsentedMember, LocaleChoice, MeOutputBody};
use crate::app::UseCases;

// The body of `updateLocale`: the UI and email language.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateLocaleInput {
    #[schema(inline)]
    locale: LocaleChoice,
}

#[utoipa::path(
    put,
    path = "/me/locale",
    operation_id = "updateLocale",
    tag = "users",
    summary = "Set the language",
    security(("memberBearer" = [])),
    request_body = UpdateLocaleInput,
    responses((status = 200, description = "OK", body = MeOutputBody))
)]
pub(super) async fn update_locale(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Json(body): Json<UpdateLocaleInput>,
) -> HttpResult<Json<MeOutputBody>> {
    let me = cases
        .update_locale(&member.user_id, body.locale.into())
        .await?;
    Ok(Json(me.into()))
}
