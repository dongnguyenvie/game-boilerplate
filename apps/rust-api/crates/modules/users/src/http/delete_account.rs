//! `deleteAccount`: `POST /v1/me/deletion`, open before consent.

use std::sync::Arc;

use axum::extract::State;
use chrono::{DateTime, Utc};
use rb_kernel_core::{AppError, FieldError};
use rb_kernel_http::{HttpResult, Json, MemberAuth};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::app::{AccountDeletion, UseCases};
use crate::domain::DELETION_REASON_MAX;

// The optional reason of the deletion.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteAccountInput {
    #[schema(max_length = 500, nullable = false)]
    reason: Option<String>,
}

// When the account was deleted and when the purge removes it.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = AccountDeletion)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountDeletionBody {
    deleted_at: DateTime<Utc>,
    purge_at: DateTime<Utc>,
}

// Says when the purge removes the data.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteAccountOutputBody {
    deletion: AccountDeletionBody,
}

impl From<AccountDeletion> for DeleteAccountOutputBody {
    fn from(d: AccountDeletion) -> Self {
        Self {
            deletion: AccountDeletionBody {
                deleted_at: d.deleted_at,
                purge_at: d.purge_at,
            },
        }
    }
}

#[utoipa::path(
    post,
    path = "/me/deletion",
    operation_id = "deleteAccount",
    tag = "users",
    summary = "Delete my account",
    security(("memberBearer" = [])),
    request_body = DeleteAccountInput,
    responses((status = 200, description = "OK", body = DeleteAccountOutputBody))
)]
pub(super) async fn delete_account(
    State(cases): State<Arc<UseCases>>,
    MemberAuth(member): MemberAuth,
    Json(body): Json<DeleteAccountInput>,
) -> HttpResult<Json<DeleteAccountOutputBody>> {
    if body
        .reason
        .as_deref()
        .is_some_and(|r| r.chars().count() > DELETION_REASON_MAX)
    {
        return Err(AppError::validation([FieldError::new(
            "body.reason",
            "expected length <= 500",
        )])
        .into());
    }
    let out = cases
        .delete_account(&member.user_id, body.reason.as_deref())
        .await?;
    Ok(Json(out.into()))
}
