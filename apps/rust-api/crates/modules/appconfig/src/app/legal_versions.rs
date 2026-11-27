use rb_kernel_core::AppError;
use rb_kernel_core::enums::LegalDocumentType;

use super::UseCases;
use super::cache::{self, VERSIONS_KEY, VERSIONS_TTL};
use crate::domain::{DEFAULT_LEGAL_LOCALE, Version};

impl UseCases {
    /// The current version of each document type; the English document decides, both languages
    /// being published together. Cached for five minutes.
    pub async fn legal_versions(&self) -> Result<Vec<Version>, AppError> {
        if let Some(hit) = cache::get::<Vec<Version>>(self.cache.as_ref(), VERSIONS_KEY).await {
            return Ok(hit);
        }
        let mut out = Vec::with_capacity(LegalDocumentType::ALL.len());
        for &doc_type in LegalDocumentType::ALL {
            let latest = self
                .repo
                .latest_legal(self.db.conn(), doc_type, DEFAULT_LEGAL_LOCALE)
                .await
                .map_err(AppError::internal)?;
            out.push(Version {
                doc_type,
                version: latest.as_ref().map(|d| d.version.clone()),
                published_at: latest.map(|d| d.published_at),
            });
        }
        cache::set(self.cache.as_ref(), VERSIONS_KEY, &out, VERSIONS_TTL).await;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use rb_kernel_core::enums::{LegalDocumentType, Locale};

    use crate::testutil::*;

    #[tokio::test]
    async fn versions_per_type() {
        let repo = FakeRepo::with(
            base_settings(),
            vec![
                doc(
                    LegalDocumentType::Terms,
                    Locale::En,
                    "3",
                    "2026-03-01T00:00:00Z",
                ),
                doc(
                    LegalDocumentType::Terms,
                    Locale::En,
                    "2",
                    "2026-02-01T00:00:00Z",
                ),
                doc(
                    LegalDocumentType::Privacy,
                    Locale::Vi,
                    "9",
                    "2026-03-01T00:00:00Z",
                ),
            ],
        );
        let c = cases(repo.clone());
        let v = c.legal_versions().await.unwrap();
        // One entry per type, in enum order, English versions only.
        let order: Vec<_> = v.iter().map(|x| x.doc_type).collect();
        assert_eq!(order, LegalDocumentType::ALL);
        assert_eq!(v[0].version.as_deref(), Some("3"));
        assert_eq!(v[0].published_at, Some(at("2026-03-01T00:00:00Z")));
        assert!(
            v[1].version.is_none() && v[1].published_at.is_none(),
            "Vietnamese only is unpublished"
        );
        assert!(v[2].version.is_none());
        // The second call is served from the cache.
        let reads = repo.legal_reads.load(Ordering::SeqCst);
        assert_eq!(reads, LegalDocumentType::ALL.len());
        assert_eq!(c.legal_versions().await.unwrap(), v);
        assert_eq!(repo.legal_reads.load(Ordering::SeqCst), reads);
    }
}
