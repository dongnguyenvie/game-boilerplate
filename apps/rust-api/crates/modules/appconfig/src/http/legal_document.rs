//! `legalDocument`: `GET /v1/legal-documents/{type}`.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::{HttpResult, Json, Path, Query};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::schemas::{LegalDocument, LegalType, LocaleQuery};
use crate::app::UseCases;

// The path of `legalDocument`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct LegalDocumentPath {
    #[param(inline)]
    r#type: LegalType,
}

// The query of `legalDocument`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LegalDocumentQuery {
    #[serde(default)]
    #[param(inline)]
    locale: LocaleQuery,
}

// `document` is null while nothing is published; the contract types it as the bare object.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LegalDocumentOutputBody {
    #[schema(value_type = LegalDocument)]
    pub(super) document: Option<LegalDocument>,
}

#[utoipa::path(
    get,
    path = "/legal-documents/{type}",
    operation_id = "legalDocument",
    tag = "appconfig",
    summary = "Current legal document (public; falls back to English)",
    params(LegalDocumentPath, LegalDocumentQuery),
    responses((status = 200, description = "OK", body = LegalDocumentOutputBody))
)]
pub(super) async fn legal_document(
    State(cases): State<Arc<UseCases>>,
    Path(path): Path<LegalDocumentPath>,
    Query(q): Query<LegalDocumentQuery>,
) -> HttpResult<Json<LegalDocumentOutputBody>> {
    let document = cases
        .legal_document(path.r#type.into(), q.locale.into())
        .await?;
    Ok(Json(LegalDocumentOutputBody {
        document: document.map(Into::into),
    }))
}

#[cfg(test)]
mod tests {
    use rb_kernel_core::enums::{LegalDocumentType::*, Locale};
    use serde_json::json;

    use crate::testutil::*;

    #[tokio::test]
    async fn legal_document_http() {
        let c = cases(FakeRepo::with(
            base_settings(),
            vec![
                doc(Terms, Locale::En, "2", "2026-02-01T00:00:00Z"),
                doc(Privacy, Locale::En, "1", "2026-01-01T00:00:00Z"),
            ],
        ));
        // `locale=vi` has no Vietnamese text: the English one.
        let (status, body) = get_json(c.clone(), "/v1/legal-documents/TERMS?locale=vi").await;
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({ "document": {
                "id": "TERMS-en-2",
                "type": "TERMS",
                "locale": "en",
                "version": "2",
                "content": "TERMS 2 in en",
                "publishedAt": "2026-02-01T00:00:00Z"
            }})
        );
        // The locale defaults to English.
        let (_, body) = get_json(c.clone(), "/v1/legal-documents/PRIVACY").await;
        assert_eq!(body["document"]["type"], "PRIVACY");
        // Unpublished: the document is null, not a 404.
        let (status, body) = get_json(c.clone(), "/v1/legal-documents/COMMUNITY_GUIDELINES").await;
        assert_eq!(status, 200);
        assert_eq!(body, json!({ "document": null }));
        // An unknown type or locale is refused.
        let (status, _) = get_json(c.clone(), "/v1/legal-documents/NOPE").await;
        assert_eq!(status, 422);
        let (status, _) = get_json(c, "/v1/legal-documents/TERMS?locale=fr").await;
        assert_eq!(status, 422);
    }
}
