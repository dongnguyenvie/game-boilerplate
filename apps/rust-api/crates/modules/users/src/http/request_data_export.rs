//! `requestDataExport`: `POST /v1/me/data-exports`.

use std::sync::Arc;

use axum::extract::State;
use chrono::{DateTime, Utc};
use rb_kernel_http::{HttpResult, Json};
use serde::Serialize;
use utoipa::ToSchema;

use super::schemas::ConsentedMember;
use crate::app::{DataExport as DataExportRow, UseCases};

// The member's export; the file key is never exposed.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DataExport {
    id: String,
    status: String,
    requested_at: DateTime<Utc>,
    #[schema(required = true)]
    ready_at: Option<DateTime<Utc>>,
    #[schema(required = true)]
    expires_at: Option<DateTime<Utc>>,
}

// The latest export, or null (`myDataExport`); the export just queued (`requestDataExport`).
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DataExportOutputBody {
    #[schema(required = true, nullable = false)]
    data_export: Option<DataExport>,
}

impl DataExportOutputBody {
    pub(super) fn of(e: Option<DataExportRow>) -> Self {
        Self {
            data_export: e.map(|e| DataExport {
                id: e.id,
                status: e.status,
                requested_at: e.requested_at,
                ready_at: e.ready_at,
                expires_at: e.expires_at,
            }),
        }
    }
}

#[utoipa::path(
    post,
    path = "/me/data-exports",
    operation_id = "requestDataExport",
    tag = "users",
    summary = "Ask for a copy of my data",
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = DataExportOutputBody))
)]
pub(super) async fn request_data_export(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
) -> HttpResult<Json<DataExportOutputBody>> {
    let export = cases.request_data_export(&member.user_id).await?;
    Ok(Json(DataExportOutputBody::of(Some(export))))
}
