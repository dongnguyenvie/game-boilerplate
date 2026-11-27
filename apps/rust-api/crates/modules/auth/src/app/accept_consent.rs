use rb_kernel_core::enums::ConsentDocument;
use rb_kernel_core::{AppError, ids};
use rb_mod_auth_port::ClientMeta;

use super::{LegalVersions, UseCases};
use crate::domain::{Consent, non_empty};

impl UseCases {
    /// Records the member's acceptance of the current Terms and Privacy: a missing or
    /// stale pair is refused.
    pub async fn accept_consent(
        &self,
        user_id: &str,
        versions: &LegalVersions,
        meta: &ClientMeta,
    ) -> Result<(), AppError> {
        self.consents.assert_current(Some(versions)).await?;
        let now = self.clock.now();
        let row = |document: ConsentDocument, version: &str| Consent {
            id: ids::new_string(),
            user_id: user_id.to_owned(),
            document: document.as_str().to_owned(),
            version: version.to_owned(),
            accepted_at: now,
            ip: non_empty(&meta.ip),
            user_agent: non_empty(&meta.user_agent),
            platform: None,
            app_version: None,
            created_at: now,
        };
        let rows = [
            row(ConsentDocument::Terms, &versions.terms),
            row(ConsentDocument::Privacy, &versions.privacy),
        ];
        let mut tx = self.db.begin().await?;
        self.repo.create_consents(tx.conn(), &rows).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::LegalVersions;
    use crate::app::testing::Harness;
    use rb_mod_auth_port::ClientMeta;

    fn pair(t: &str, p: &str) -> LegalVersions {
        LegalVersions {
            terms: t.into(),
            privacy: p.into(),
        }
    }

    #[tokio::test]
    async fn accept_consent_rules() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let meta = ClientMeta {
            ip: "1.1.1.1".into(),
            user_agent: "ua".into(),
        };
        let e = h
            .cases
            .accept_consent("u1", &pair("t0", "p1"), &meta)
            .await
            .unwrap_err();
        assert_eq!((e.status(), e.code()), (403, "CONSENT_OUTDATED"));
        assert!(h.repo.consents.lock().unwrap().is_empty());
        h.cases
            .accept_consent("u1", &pair("t1", "p1"), &meta)
            .await
            .unwrap();
        let mut rows: Vec<(String, String, Option<String>)> = h
            .repo
            .consents
            .lock()
            .unwrap()
            .iter()
            .map(|c| (c.document.clone(), c.version.clone(), c.ip.clone()))
            .collect();
        rows.sort();
        assert_eq!(
            rows,
            vec![
                (
                    "PRIVACY".to_owned(),
                    "p1".to_owned(),
                    Some("1.1.1.1".to_owned())
                ),
                (
                    "TERMS".to_owned(),
                    "t1".to_owned(),
                    Some("1.1.1.1".to_owned())
                ),
            ]
        );
    }
}
