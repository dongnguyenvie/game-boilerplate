//! `legalDocumentVersions`: `GET /v1/legal-documents`.

use std::sync::Arc;

use axum::extract::State;
use chrono::{DateTime, Utc};
use rb_kernel_http::{HttpResult, Json};
use serde::Serialize;
use utoipa::ToSchema;

use super::schemas::LegalType;
use crate::app::UseCases;

#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    // A plain string in the contract.
    #[serde(rename = "type")]
    #[schema(value_type = String)]
    doc_type: LegalType,
    #[schema(required = true)]
    version: Option<String>,
    #[schema(required = true)]
    published_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LegalDocumentVersionsOutputBody {
    // Nullable in the contract; the handler always sends a list (`[]` when empty).
    #[schema(required = true)]
    versions: Option<Vec<Version>>,
}

#[utoipa::path(
    get,
    path = "/legal-documents",
    operation_id = "legalDocumentVersions",
    tag = "appconfig",
    summary = "Current version of each legal document (public)",
    responses((status = 200, description = "OK", body = LegalDocumentVersionsOutputBody))
)]
pub(super) async fn legal_document_versions(
    State(cases): State<Arc<UseCases>>,
) -> HttpResult<Json<LegalDocumentVersionsOutputBody>> {
    let versions = cases
        .legal_versions()
        .await?
        .into_iter()
        .map(|v| Version {
            doc_type: v.doc_type.into(),
            version: v.version,
            published_at: v.published_at,
        })
        .collect();
    Ok(Json(LegalDocumentVersionsOutputBody {
        versions: Some(versions),
    }))
}

#[cfg(test)]
mod tests {
    use rb_kernel_core::enums::{LegalDocumentType::*, Locale};
    use serde_json::json;

    use crate::testutil::*;

    #[tokio::test]
    async fn legal_document_versions_http() {
        let c = cases(FakeRepo::with(
            base_settings(),
            vec![doc(Terms, Locale::En, "3", "2026-03-01T00:00:00Z")],
        ));
        let (status, body) = get_json(c, "/v1/legal-documents").await;
        assert_eq!(status, 200);
        // The three types in enum order; unpublished ones have null version and date.
        assert_eq!(
            body,
            json!({ "versions": [
                { "type": "TERMS", "version": "3", "publishedAt": "2026-03-01T00:00:00Z" },
                { "type": "PRIVACY", "version": null, "publishedAt": null },
                { "type": "COMMUNITY_GUIDELINES", "version": null, "publishedAt": null },
            ]})
        );
    }
}
