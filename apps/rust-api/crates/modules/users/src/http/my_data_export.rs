//! `myDataExport`: `GET /v1/me/data-exports/latest`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json};

use super::request_data_export::DataExportOutputBody;
use super::schemas::ConsentedMember;
use crate::app::UseCases;

#[utoipa::path(
    get,
    path = "/me/data-exports/latest",
    operation_id = "myDataExport",
    tag = "users",
    summary = "My latest data export",
    security(("memberBearer" = [])),
    responses((status = 200, description = "OK", body = DataExportOutputBody))
)]
pub(super) async fn my_data_export(
    State(cases): State<Arc<UseCases>>,
    member: ConsentedMember,
) -> HttpResult<Json<DataExportOutputBody>> {
    let export = cases.my_data_export(&member.user_id).await?;
    Ok(Json(DataExportOutputBody::of(export)))
}
