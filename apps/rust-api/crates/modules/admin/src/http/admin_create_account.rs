//! `adminCreateAccount`: `POST /v1/admin/accounts`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use rb_kernel_core::enums::PermissionKey;
use rb_kernel_http::{AdminAuth, HttpResult, Json, RequestContext};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::schemas::{caller, check_email, check_len};
use super::staff_schemas::{AccountBody, RoleChoice};
use crate::app::UseCases;

// The body of `adminCreateAccount`.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAccountBody {
    #[schema(format = "email", max_length = 254)]
    email: String,
    #[schema(inline)]
    role: RoleChoice,
}

// The response of `adminCreateAccount`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invitation {
    account: AccountBody,
    /// Shown once to the inviting admin; also mailed to the invitee
    temporary_password: String,
    invite_email_queued: bool,
}

#[utoipa::path(
    post,
    path = "/admin/accounts",
    operation_id = "adminCreateAccount",
    tag = "admin-accounts",
    summary = "Invite a staff member with a temporary password",
    security(("adminBearer" = [])),
    request_body = CreateAccountBody,
    responses((status = 201, description = "Created", body = Invitation))
)]
pub(super) async fn admin_create_account(
    State(cases): State<Arc<UseCases>>,
    ctx: RequestContext,
    AdminAuth(admin): AdminAuth,
    Json(body): Json<CreateAccountBody>,
) -> HttpResult<(StatusCode, Json<Invitation>)> {
    let caller = caller(&ctx);
    cases
        .require(
            &admin,
            &caller,
            "adminCreateAccount",
            PermissionKey::AdminWrite,
        )
        .await?;
    check_email("body.email", &body.email)?;
    check_len("body.email", &body.email, 0, Some(254))?;
    let out = cases
        .admin_create_account(&caller, &admin.admin_id, &body.email, body.role.into())
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(Invitation {
            account: out.account.into(),
            temporary_password: out.temporary_password,
            invite_email_queued: out.invite_email_queued,
        }),
    ))
}
