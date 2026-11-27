use rb_kernel_core::AppError;
use rb_kernel_core::enums::{LegalDocumentType, Locale};

use super::UseCases;
use crate::domain::{DEFAULT_LEGAL_LOCALE, LegalDocument};

impl UseCases {
    /// The current document in `locale`, falling back to English; `None` when none is published.
    pub async fn legal_document(
        &self,
        doc_type: LegalDocumentType,
        locale: Locale,
    ) -> Result<Option<LegalDocument>, AppError> {
        let mut doc = self
            .repo
            .latest_legal(self.db.conn(), doc_type, locale)
            .await
            .map_err(AppError::internal)?;
        if doc.is_none() && locale != DEFAULT_LEGAL_LOCALE {
            doc = self
                .repo
                .latest_legal(self.db.conn(), doc_type, DEFAULT_LEGAL_LOCALE)
                .await
                .map_err(AppError::internal)?;
        }
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use rb_kernel_core::enums::{LegalDocumentType::*, Locale};

    use crate::testutil::*;

    #[tokio::test]
    async fn locale_fallback() {
        let docs = vec![
            doc(Terms, Locale::En, "2", "2026-02-01T00:00:00Z"),
            doc(Terms, Locale::En, "1", "2026-01-01T00:00:00Z"),
            doc(Terms, Locale::Vi, "2", "2026-02-01T00:00:00Z"),
            doc(Privacy, Locale::En, "1", "2026-01-01T00:00:00Z"),
        ];
        let c = cases(FakeRepo::with(base_settings(), docs));
        // The newest of the locale.
        let d = c.legal_document(Terms, Locale::En).await.unwrap().unwrap();
        assert_eq!((d.version.as_str(), d.locale), ("2", Locale::En));
        let d = c.legal_document(Terms, Locale::Vi).await.unwrap().unwrap();
        assert_eq!(d.locale, Locale::Vi);
        // No Vietnamese privacy text: English.
        let d = c
            .legal_document(Privacy, Locale::Vi)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(d.locale, Locale::En);
        // Nothing published at all: None.
        assert!(
            c.legal_document(CommunityGuidelines, Locale::Vi)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            c.legal_document(CommunityGuidelines, Locale::En)
                .await
                .unwrap()
                .is_none()
        );
    }
}
