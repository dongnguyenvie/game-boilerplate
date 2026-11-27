use rb_kernel_core::AppError;
use rb_kernel_core::enums::LegalDocumentType;

use super::UseCases;
use crate::domain::{UNPUBLISHED_LEGAL_VERSION, Version};

/// The Terms and Privacy versions a member must have accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consents {
    pub terms: String,
    pub privacy: String,
}

impl UseCases {
    /// The versions a member must accept; before the first publish both are `"1"`.
    pub async fn consent_versions(&self) -> Result<Consents, AppError> {
        let versions = self.legal_versions().await?;
        let find = |t: LegalDocumentType| {
            versions
                .iter()
                .find(|v: &&Version| v.doc_type == t)
                .and_then(|v| v.version.clone())
                .unwrap_or_else(|| UNPUBLISHED_LEGAL_VERSION.to_owned())
        };
        Ok(Consents {
            terms: find(LegalDocumentType::Terms),
            privacy: find(LegalDocumentType::Privacy),
        })
    }
}

#[cfg(test)]
mod tests {
    use rb_kernel_core::enums::{LegalDocumentType, Locale};

    use crate::testutil::*;

    #[tokio::test]
    async fn unpublished_is_one() {
        let c = cases(FakeRepo::with(base_settings(), vec![]));
        let v = c.consent_versions().await.unwrap();
        assert_eq!((v.terms.as_str(), v.privacy.as_str()), ("1", "1"));
        let c = cases(FakeRepo::with(
            base_settings(),
            vec![doc(
                LegalDocumentType::Terms,
                Locale::En,
                "4",
                "2026-03-01T00:00:00Z",
            )],
        ));
        let v = c.consent_versions().await.unwrap();
        assert_eq!((v.terms.as_str(), v.privacy.as_str()), ("4", "1"));
    }
}
