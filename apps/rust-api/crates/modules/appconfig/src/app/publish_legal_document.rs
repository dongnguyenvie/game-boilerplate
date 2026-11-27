use rb_kernel_core::enums::{LegalDocumentType, Locale};
use rb_kernel_core::{AppError, codes, ids};
use serde_json::json;

use super::cache::VERSIONS_KEY;
use super::{Meta, UseCases};
use crate::domain::{
    AUDIT_ACTION_LEGAL_PUBLISH, AUDIT_ENTITY_LEGAL_DOCUMENT, LegalDocument, is_legal_version,
};

/// A new document version.
#[derive(Debug, Clone)]
pub struct PublishInput {
    pub doc_type: LegalDocumentType,
    pub locale: Locale,
    pub version: String,
    pub content: String,
}

impl UseCases {
    /// Inserts a new version: the latest `published_at` is current, and a new Terms or
    /// Privacy version makes every member accept again.
    pub async fn publish_legal_document(
        &self,
        actor_id: &str,
        input: PublishInput,
        meta: Meta,
    ) -> Result<LegalDocument, AppError> {
        if !is_legal_version(&input.version) {
            return Err(AppError::bad_request(codes::INVALID_VERSION, ""));
        }
        let doc = LegalDocument {
            id: ids::new_string(),
            doc_type: input.doc_type,
            locale: input.locale,
            version: input.version,
            content: input.content,
            published_at: self.clock.now(),
        };
        let mut tx = self.db.begin().await.map_err(AppError::internal)?;
        if let Err(e) = self.repo.create_legal(tx.conn(), &doc, actor_id).await {
            let _ = tx.rollback().await;
            return Err(
                if e.constraint_kind() == Some(rb_kernel_db::ConstraintKind::Unique) {
                    AppError::bad_request(codes::VERSION_EXISTS, "")
                } else {
                    AppError::internal(e)
                },
            );
        }
        let after = json!({
            "type": doc.doc_type.as_str(),
            "locale": doc.locale.as_str(),
            "version": doc.version,
        });
        if let Err(e) = self
            .record(
                &mut tx,
                actor_id,
                AUDIT_ACTION_LEGAL_PUBLISH,
                AUDIT_ENTITY_LEGAL_DOCUMENT,
                &doc.id,
                None,
                Some(after),
                &meta,
            )
            .await
        {
            let _ = tx.rollback().await;
            return Err(e);
        }
        tx.commit().await.map_err(AppError::internal)?;
        let _ = self.cache.delete(&[VERSIONS_KEY]).await;
        Ok(doc)
    }
}
