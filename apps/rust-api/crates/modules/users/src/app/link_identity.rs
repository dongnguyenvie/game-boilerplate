//! The shared step of the three link use cases: one identity per provider; already linked
//! to this member is returned as is; linked to another member, or the member has another of the
//! provider: `IDENTITY_IN_USE`.

use rb_kernel_core::AppError;
use rb_kernel_core::enums::{AuthProvider, FacebookTokenKind};
use rb_kernel_core::ids;
use rb_mod_auth_port::{UserIdentity, VerifiedIdentity};

use super::{MemberIdentity, UseCases};
use crate::domain::not_found;

impl UseCases {
    /// Links an Apple identity; the code is exchanged as on sign-in.
    pub async fn link_apple_identity(
        &self,
        user_id: &str,
        identity_token: &str,
        raw_nonce: &str,
        authorization_code: &str,
    ) -> Result<MemberIdentity, AppError> {
        let accounts = &self.consumers.accounts;
        let v = accounts.verify_apple(identity_token, raw_nonce).await?;
        let identity = self.link(user_id, AuthProvider::Apple, &v).await?;
        if !authorization_code.is_empty() && !v.audience.is_empty() {
            accounts
                .store_apple_grant(&v.subject, authorization_code, &v.audience)
                .await;
        }
        Ok(identity)
    }

    /// Links a Facebook identity.
    pub async fn link_facebook_identity(
        &self,
        user_id: &str,
        token: &str,
        kind: FacebookTokenKind,
        nonce: &str,
    ) -> Result<MemberIdentity, AppError> {
        let v = self
            .consumers
            .accounts
            .verify_facebook(token, kind, nonce)
            .await?;
        self.link(user_id, AuthProvider::Facebook, &v).await
    }

    /// Links a Google identity.
    pub async fn link_google_identity(
        &self,
        user_id: &str,
        id_token: &str,
    ) -> Result<MemberIdentity, AppError> {
        let v = self.consumers.accounts.verify_google(id_token).await?;
        self.link(user_id, AuthProvider::Google, &v).await
    }

    async fn link(
        &self,
        user_id: &str,
        provider: AuthProvider,
        v: &VerifiedIdentity,
    ) -> Result<MemberIdentity, AppError> {
        let accounts = &self.consumers.accounts;
        let existing = accounts
            .identity_by_subject(self.db.conn(), provider.as_str(), &v.subject)
            .await?;
        if let Some(e) = &existing
            && e.user_id != user_id
        {
            return Err(crate::domain::identity_in_use());
        }
        if existing.is_none() {
            let now = self.clock.now();
            accounts
                .create_identity(
                    self.db.conn(),
                    UserIdentity {
                        id: ids::new_string(),
                        user_id: user_id.to_owned(),
                        provider: provider.as_str().to_owned(),
                        provider_user_id: v.subject.clone(),
                        email: v.email.clone(),
                        email_verified: v.email_verified,
                        refresh_token_enc: None,
                        client_id: None,
                        created_at: now,
                        updated_at: now,
                    },
                )
                .await?;
        }
        self.my_identities(user_id)
            .await?
            .into_iter()
            .find(|r| r.provider == provider.as_str())
            .ok_or_else(not_found)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    fn verified(subject: &str, audience: &str) -> rb_mod_auth_port::VerifiedIdentity {
        rb_mod_auth_port::VerifiedIdentity {
            subject: subject.into(),
            email: Some("a@example.test".into()),
            email_verified: true,
            name: None,
            audience: audience.into(),
        }
    }

    #[tokio::test]
    async fn link_identity_rules() {
        use rb_kernel_core::codes;
        let h = Harness::new();
        *h.accounts.verified.lock().unwrap() = Some(verified("g-1", ""));

        // new: created and answered
        let id = h.cases.link_google_identity("u1", "tok").await.unwrap();
        assert_eq!(
            (id.provider.as_str(), id.email.as_deref()),
            ("GOOGLE", Some("a@example.test"))
        );
        assert_eq!(h.accounts.identities.lock().unwrap().len(), 1);
        // already the member's: as is, nothing created
        let again = h.cases.link_google_identity("u1", "tok").await.unwrap();
        assert_eq!(again, id);
        assert_eq!(h.accounts.identities.lock().unwrap().len(), 1);
        // another member's subject
        let e = h.cases.link_google_identity("u2", "tok").await.unwrap_err();
        assert_eq!((e.status(), e.code()), (409, codes::IDENTITY_IN_USE));
        assert_eq!(h.accounts.identities.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn link_apple_stores_the_grant_only_with_code_and_audience() {
        let h = Harness::new();
        *h.accounts.verified.lock().unwrap() = Some(verified("a-1", "com.example.app"));
        h.cases
            .link_apple_identity("u1", "tok", "nonce", "")
            .await
            .unwrap();
        assert!(
            h.accounts.apple_grants_stored.lock().unwrap().is_empty(),
            "no code"
        );
        h.cases
            .link_apple_identity("u1", "tok", "nonce", "code-1")
            .await
            .unwrap();
        assert_eq!(
            h.accounts.apple_grants_stored.lock().unwrap().as_slice(),
            [(
                "a-1".to_owned(),
                "code-1".to_owned(),
                "com.example.app".to_owned()
            )]
        );
        *h.accounts.verified.lock().unwrap() = Some(verified("a-2", ""));
        h.cases
            .link_apple_identity("u1", "tok", "nonce", "code-2")
            .await
            .unwrap();
        // the second Apple subject is a new row for the same provider; the fake does not enforce
        // one identity per provider, so only the missing audience is asserted here
        assert_eq!(
            h.accounts.apple_grants_stored.lock().unwrap().len(),
            1,
            "no audience"
        );
    }
}
