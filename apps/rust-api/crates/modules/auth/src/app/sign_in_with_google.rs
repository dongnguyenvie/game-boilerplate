use rb_kernel_core::AppError;
use rb_kernel_core::enums::AuthProvider;
use rb_mod_auth_port::AuthPayload;

use super::UseCases;
use super::sign_in::{SignInContext, VerifiedSignIn};

impl UseCases {
    /// Signs in with a Google ID token: the first sign-in signs up.
    pub async fn sign_in_with_google(
        &self,
        id_token: &str,
        sc: &SignInContext,
    ) -> Result<AuthPayload, AppError> {
        let v = self.verify_google(id_token).await?;
        self.sign_in(&VerifiedSignIn::from_identity(AuthProvider::Google, v), sc)
            .await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::IdpSettings;
    use crate::app::testing::{Harness, sign_in_ctx};
    use rb_mod_auth_port::VerifiedIdentity;

    fn on() -> IdpSettings {
        IdpSettings {
            google_client_ids: vec!["g".into()],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn sign_in_with_google_rules() {
        // the verifier refuses (unverified or bad token): INVALID_ID_TOKEN, no member
        let h = Harness::with(on(), vec![]);
        let e = h
            .cases
            .sign_in_with_google("bad", &sign_in_ctx("d1"))
            .await
            .unwrap_err();
        assert_eq!((e.status(), e.code()), (401, "INVALID_ID_TOKEN"));
        assert!(h.members.rows.lock().unwrap().is_empty());
        // unconfigured: the same
        let off = Harness::new();
        *off.verifier.0.lock().unwrap() = Some(VerifiedIdentity {
            subject: "g1".into(),
            email: Some("a@x.io".into()),
            email_verified: true,
            name: None,
            audience: String::new(),
        });
        let e = off
            .cases
            .sign_in_with_google("t", &sign_in_ctx("d1"))
            .await
            .unwrap_err();
        assert_eq!(e.code(), "INVALID_ID_TOKEN");
    }

    #[tokio::test]
    async fn signs_a_verified_token_in() {
        let Some(mut h) = Harness::with_db() else {
            return;
        };
        h.verifier = h.verifier.clone();
        let h2 = Harness::with(on(), vec![]);
        drop(h2);
        // rebuild with a configured Google and the database
        let url = crate::app::testing::database_url().unwrap();
        let _ = url;
        h = Harness::with_db_and(on());
        *h.verifier.0.lock().unwrap() = Some(VerifiedIdentity {
            subject: "g1".into(),
            email: Some("a@x.io".into()),
            email_verified: true,
            name: Some("Ada".into()),
            audience: String::new(),
        });
        let p = h
            .cases
            .sign_in_with_google("t", &sign_in_ctx("d1"))
            .await
            .unwrap();
        assert!(p.is_new_user);
        let m = h.members.rows.lock().unwrap()[0].clone();
        assert_eq!(
            (m.email.as_str(), m.name.as_deref()),
            ("a@x.io", Some("Ada"))
        );
        assert_eq!(h.repo.identities.lock().unwrap()[0].provider, "GOOGLE");
    }
}
