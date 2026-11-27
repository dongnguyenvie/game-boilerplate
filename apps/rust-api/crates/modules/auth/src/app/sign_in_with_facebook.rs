use rb_kernel_core::AppError;
use rb_kernel_core::enums::{AuthProvider, FacebookTokenKind};
use rb_mod_auth_port::AuthPayload;

use super::UseCases;
use super::sign_in::{SignInContext, VerifiedSignIn};

impl UseCases {
    /// Signs in with a Facebook token of either kind.
    pub async fn sign_in_with_facebook(
        &self,
        token: &str,
        kind: FacebookTokenKind,
        nonce: &str,
        sc: &SignInContext,
    ) -> Result<AuthPayload, AppError> {
        let v = self.verify_facebook(token, kind, nonce).await?;
        self.sign_in(
            &VerifiedSignIn::from_identity(AuthProvider::Facebook, v),
            sc,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::IdpSettings;
    use crate::app::testing::{Harness, member, sign_in_ctx};
    use rb_kernel_core::enums::FacebookTokenKind;
    use rb_mod_auth_port::VerifiedIdentity;

    fn on() -> IdpSettings {
        IdpSettings {
            facebook_app_id: "app".into(),
            facebook_secret: "secret".into(),
            ..Default::default()
        }
    }

    fn verified() -> VerifiedIdentity {
        VerifiedIdentity {
            subject: "f1".into(),
            email: Some("a@x.io".into()),
            email_verified: true,
            name: None,
            audience: String::new(),
        }
    }

    #[tokio::test]
    async fn sign_in_with_facebook_rules() {
        let ctx = sign_in_ctx("d1");
        let h = Harness::with(on(), vec![]);
        *h.verifier.0.lock().unwrap() = Some(verified());
        // Limited Login needs a nonce
        let e = h
            .cases
            .sign_in_with_facebook("t", FacebookTokenKind::LimitedLogin, "", &ctx)
            .await
            .unwrap_err();
        assert_eq!((e.status(), e.code()), (401, "INVALID_ID_TOKEN"));
        // unconfigured app id or secret is refused too
        let off = Harness::new();
        *off.verifier.0.lock().unwrap() = Some(verified());
        let e = off
            .cases
            .sign_in_with_facebook("t", FacebookTokenKind::LimitedLogin, "n", &ctx)
            .await
            .unwrap_err();
        assert_eq!(e.code(), "INVALID_ID_TOKEN");
        let no_secret = Harness::with(
            IdpSettings {
                facebook_app_id: "app".into(),
                ..Default::default()
            },
            vec![],
        );
        *no_secret.verifier.0.lock().unwrap() = Some(verified());
        let e = no_secret
            .cases
            .sign_in_with_facebook("t", FacebookTokenKind::AccessToken, "", &ctx)
            .await
            .unwrap_err();
        assert_eq!(e.code(), "INVALID_ID_TOKEN");
        assert!(h.members.rows.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn facebook_never_links_by_email() {
        let Some(_) = Harness::with_db() else {
            return;
        };
        let h = Harness::with_db_and(on());
        *h.verifier.0.lock().unwrap() = Some(verified());
        h.members.put(member("u1", "a@x.io", "ACTIVE"));
        // the member's email is taken: every create answers the unique-email conflict
        h.members
            .conflicts
            .store(100, std::sync::atomic::Ordering::SeqCst);
        for (kind, nonce) in [
            (FacebookTokenKind::LimitedLogin, "n"),
            (FacebookTokenKind::AccessToken, ""),
        ] {
            let e = h
                .cases
                .sign_in_with_facebook("t", kind, nonce, &sign_in_ctx("d1"))
                .await
                .unwrap_err();
            assert_eq!((e.status(), e.code()), (409, "IDENTITY_IN_USE"));
        }
        assert!(h.repo.identities.lock().unwrap().is_empty());
        assert_eq!(h.members.rows.lock().unwrap().len(), 1);
    }
}
