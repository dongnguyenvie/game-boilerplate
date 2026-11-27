use rb_kernel_core::AppError;
use rb_kernel_core::enums::AuthProvider;
use rb_mod_auth_port::AuthPayload;

use super::UseCases;
use super::sign_in::{SignInContext, VerifiedSignIn};

/// What `signInWithApple` takes besides the sign-in context.
#[derive(Debug, Clone, Default)]
pub struct AppleSignIn {
    pub identity_token: String,
    pub raw_nonce: String,
    /// Apple sends the name on the first sign-in only.
    pub given_name: String,
    pub family_name: String,
    /// Exchanged so the grant can be revoked; empty skips it.
    pub authorization_code: String,
}

impl UseCases {
    /// Signs in with an Apple identity token and stores the grant: the name is the one
    /// the client sends, never the token's.
    pub async fn sign_in_with_apple(
        &self,
        input: &AppleSignIn,
        sc: &SignInContext,
    ) -> Result<AuthPayload, AppError> {
        let v = self
            .verify_apple(&input.identity_token, &input.raw_nonce)
            .await?;
        let subject = v.subject.clone();
        let audience = v.audience.clone();
        let mut signed = VerifiedSignIn::from_identity(AuthProvider::Apple, v);
        let name = [input.given_name.as_str(), input.family_name.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        let name = name.trim();
        signed.name = (!name.is_empty()).then(|| name.to_owned());
        let payload = self.sign_in(&signed, sc).await?;
        if !input.authorization_code.is_empty() && !audience.is_empty() {
            self.store_apple_grant(&subject, &input.authorization_code, &audience)
                .await;
        }
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::AppleSignIn;
    use crate::app::IdpSettings;
    use crate::app::testing::{Harness, sign_in_ctx};
    use rb_mod_auth_port::VerifiedIdentity;

    fn input(code: &str) -> AppleSignIn {
        AppleSignIn {
            identity_token: "t".into(),
            raw_nonce: "n".into(),
            given_name: "Ada".into(),
            family_name: "Lovelace".into(),
            authorization_code: code.into(),
        }
    }

    fn verified(aud: &str) -> VerifiedIdentity {
        VerifiedIdentity {
            subject: "a1".into(),
            email: Some("a@x.io".into()),
            email_verified: true,
            name: Some("Token Name".into()),
            audience: aud.into(),
        }
    }

    #[tokio::test]
    async fn sign_in_with_apple_rules() {
        let Some(_) = Harness::with_db() else {
            return;
        };
        let idp = IdpSettings {
            apple_audiences: vec!["bundle".into()],
            ..Default::default()
        };
        let h = Harness::with_db_and(idp.clone());
        *h.verifier.0.lock().unwrap() = Some(verified("bundle"));
        *h.grants.exchanged.lock().unwrap() = "refresh".into();
        let p = h
            .cases
            .sign_in_with_apple(&input("code"), &sign_in_ctx("d1"))
            .await
            .unwrap();
        assert!(p.is_new_user);
        // the client's names are joined; the token's name is ignored
        assert_eq!(
            h.members.rows.lock().unwrap()[0].name.as_deref(),
            Some("Ada Lovelace")
        );
        // a code and an audience: exchanged and stored
        assert_eq!(
            h.grants.exchange_calls.lock().unwrap().clone(),
            vec![("code".to_owned(), "bundle".to_owned())]
        );
        assert_eq!(h.grant_store.stored.lock().unwrap().len(), 1);
        assert_eq!(h.grant_store.stored.lock().unwrap()[0].0, "a1");

        // no code: no exchange
        let h = Harness::with_db_and(idp.clone());
        *h.verifier.0.lock().unwrap() = Some(verified("bundle"));
        *h.grants.exchanged.lock().unwrap() = "refresh".into();
        h.cases
            .sign_in_with_apple(&input(""), &sign_in_ctx("d1"))
            .await
            .unwrap();
        assert!(h.grants.exchange_calls.lock().unwrap().is_empty());
        assert!(h.grant_store.stored.lock().unwrap().is_empty());

        // no audience: no exchange
        let h = Harness::with_db_and(idp.clone());
        *h.verifier.0.lock().unwrap() = Some(verified(""));
        *h.grants.exchanged.lock().unwrap() = "refresh".into();
        h.cases
            .sign_in_with_apple(&input("code"), &sign_in_ctx("d1"))
            .await
            .unwrap();
        assert!(h.grants.exchange_calls.lock().unwrap().is_empty());
        assert!(h.grant_store.stored.lock().unwrap().is_empty());

        // no names sent: no name at all (never the token's)
        let h = Harness::with_db_and(idp);
        *h.verifier.0.lock().unwrap() = Some(verified("bundle"));
        let mut i = input("");
        i.given_name.clear();
        i.family_name.clear();
        h.cases
            .sign_in_with_apple(&i, &sign_in_ctx("d1"))
            .await
            .unwrap();
        assert_eq!(h.members.rows.lock().unwrap()[0].name, None);

        // unconfigured: refused
        let h = Harness::new();
        *h.verifier.0.lock().unwrap() = Some(verified("bundle"));
        let e = h
            .cases
            .sign_in_with_apple(&input("code"), &sign_in_ctx("d1"))
            .await
            .unwrap_err();
        assert_eq!(e.code(), "INVALID_ID_TOKEN");
    }
}
