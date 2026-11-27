//! `downloadDataExport`: `POST /v1/me/data-exports/{id}/download`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, Path};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::schemas::ConsentedMember;
use crate::app::UseCases;

// The path of `downloadDataExport`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct DownloadDataExportPath {
    id: String,
}

// A storage URL valid 5 minutes.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DownloadDataExportOutputBody {
    url: String,
}

#[utoipa::path(
    post,
    path = "/me/data-exports/{id}/download",
    operation_id = "downloadDataExport",
    tag = "users",
    summary = "A 5-minute download URL",
    security(("memberBearer" = [])),
    params(DownloadDataExportPath),
    responses((status = 200, description = "OK", body = DownloadDataExportOutputBody))
)]
pub(super) async fn download_data_export(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
    Path(path): Path<DownloadDataExportPath>,
) -> HttpResult<Json<DownloadDataExportOutputBody>> {
    let url = cases
        .download_data_export(&member.user_id, &path.id)
        .await?;
    Ok(Json(DownloadDataExportOutputBody { url }))
}
