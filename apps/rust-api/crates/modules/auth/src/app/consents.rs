//! The consent rules: the current versions, the check of an accepted pair and whether
//! a member holds the current consent. [`ConsentProvider`] needs neither the members nor the
//! guards, so the users module consumes it without building the auth module
//! (`adapters/users_auth.rs`).

use std::sync::Arc;

use rb_infra_cache::Cache;
use rb_kernel_core::AppError;
use rb_kernel_core::enums::ConsentDocument;
use rb_kernel_db::Db;

use super::{Legal, LegalVersions, Repository};
use crate::domain::{CONSENT_CACHE_TTL, consent_cache_key, consent_outdated, consent_required};

/// Answers whether a member holds the current Terms and Privacy.
pub struct ConsentProvider {
    repo: Arc<dyn Repository>,
    db: Db,
    cache: Arc<dyn Cache>,
    legal: Arc<dyn Legal>,
}

impl ConsentProvider {
    pub(crate) fn new(
        repo: Arc<dyn Repository>,
        db: Db,
        cache: Arc<dyn Cache>,
        legal: Arc<dyn Legal>,
    ) -> Self {
        Self {
            repo,
            db,
            cache,
            legal,
        }
    }

    /// The versions a member must hold now.
    pub async fn current(&self) -> Result<LegalVersions, AppError> {
        self.legal.consent_versions().await
    }

    /// Refuses a missing pair (`CONSENT_REQUIRED`) or one that is not the current pair
    /// (`CONSENT_OUTDATED`).
    pub async fn assert_current(&self, v: Option<&LegalVersions>) -> Result<(), AppError> {
        let Some(v) = v else {
            return Err(consent_required());
        };
        if *v != self.current().await? {
            return Err(consent_outdated());
        }
        Ok(())
    }

    /// Whether the member accepted the current Terms and Privacy; a yes is cached for
    /// [`CONSENT_CACHE_TTL`].
    pub async fn has(&self, user_id: &str) -> Result<bool, AppError> {
        let cur = self.current().await?;
        let key = consent_cache_key(user_id, &cur.terms, &cur.privacy);
        if let Ok(Some(_)) = self.cache.get(&key).await {
            return Ok(true);
        }
        let terms = self
            .repo
            .has_consent(
                self.db.conn(),
                user_id,
                ConsentDocument::Terms.as_str(),
                &cur.terms,
            )
            .await?;
        if !terms {
            return Ok(false);
        }
        let privacy = self
            .repo
            .has_consent(
                self.db.conn(),
                user_id,
                ConsentDocument::Privacy.as_str(),
                &cur.privacy,
            )
            .await?;
        if privacy && let Err(e) = self.cache.set(&key, b"1", CONSENT_CACHE_TTL).await {
            tracing::warn!(error = %e, "auth: consent not cached");
        }
        Ok(privacy)
    }

    /// The consent guard of member operations: 403 `CONSENT_REQUIRED` unless the member holds the
    /// current consent.
    pub async fn require(&self, user_id: &str) -> Result<(), AppError> {
        if self.has(user_id).await? {
            Ok(())
        } else {
            Err(consent_required())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::LegalVersions;
    use crate::app::testing::Harness;
    use crate::domain::{Consent, consent_cache_key};
    use chrono::Utc;

    fn pair(t: &str, p: &str) -> LegalVersions {
        LegalVersions {
            terms: t.into(),
            privacy: p.into(),
        }
    }

    fn consent(user: &str, doc: &str, version: &str) -> Consent {
        Consent {
            id: format!("{user}-{doc}-{version}"),
            user_id: user.into(),
            document: doc.into(),
            version: version.into(),
            accepted_at: Utc::now(),
            ip: None,
            user_agent: None,
            platform: None,
            app_version: None,
            created_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn assert_current_rules() {
        let h = Harness::new();
        let c = &h.cases.consents;
        assert_eq!(
            c.assert_current(None).await.unwrap_err().code(),
            "CONSENT_REQUIRED"
        );
        assert_eq!(
            c.assert_current(Some(&pair("t0", "p1")))
                .await
                .unwrap_err()
                .code(),
            "CONSENT_OUTDATED"
        );
        c.assert_current(Some(&pair("t1", "p1"))).await.unwrap();
    }

    #[tokio::test]
    async fn has_caches_yes() {
        let h = Harness::new();
        let c = &h.cases.consents;
        // a no is not cached: the next call reads again
        assert!(!c.has("u1").await.unwrap());
        assert!(!c.has("u1").await.unwrap());
        assert_eq!(*h.repo.consent_reads.lock().unwrap(), 2);
        // a half pair is a no
        h.repo
            .consents
            .lock()
            .unwrap()
            .push(consent("u1", "TERMS", "t1"));
        assert!(!c.has("u1").await.unwrap());
        // the full pair is a yes, cached under the versions
        h.repo
            .consents
            .lock()
            .unwrap()
            .push(consent("u1", "PRIVACY", "p1"));
        assert!(c.has("u1").await.unwrap());
        let reads = *h.repo.consent_reads.lock().unwrap();
        assert!(c.has("u1").await.unwrap());
        assert_eq!(*h.repo.consent_reads.lock().unwrap(), reads);
        use rb_infra_cache::Cache;
        assert!(
            h.cache
                .get(&consent_cache_key("u1", "t1", "p1"))
                .await
                .unwrap()
                .is_some()
        );
        // new versions miss the cache
        *h.legal.0.lock().unwrap() = pair("t2", "p1");
        assert!(!c.has("u1").await.unwrap());
    }
}
