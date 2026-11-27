//! The provider checks as the use cases run them: an unconfigured provider and every verifier
//! failure are 401 `INVALID_ID_TOKEN`. The provider calls themselves (JWKS, Graph, Apple) are
//! `infra::idp`, behind [`IdentityVerifier`] and [`AppleGrants`].

use std::sync::Arc;

use async_trait::async_trait;
use rb_kernel_core::AppError;
use rb_kernel_core::enums::FacebookTokenKind;
use rb_mod_auth_port::VerifiedIdentity;

use super::UseCases;
use crate::domain::invalid_id_token;

/// A provider failure: logged, never shown to the client.
pub type IdpError = Box<dyn std::error::Error + Send + Sync>;

/// The provider checks.
#[async_trait]
pub trait IdentityVerifier: Send + Sync {
    /// A Google ID token whose `aud` is one of `audiences`.
    async fn google(
        &self,
        id_token: &str,
        audiences: &[String],
    ) -> Result<VerifiedIdentity, IdpError>;
    /// An Apple identity token whose `nonce` is the hex SHA-256 of `raw_nonce`.
    async fn apple(
        &self,
        identity_token: &str,
        raw_nonce: &str,
        audiences: &[String],
    ) -> Result<VerifiedIdentity, IdpError>;
    /// A Facebook Limited Login (OIDC) token for `app_id` carrying `nonce`.
    async fn facebook_limited(
        &self,
        token: &str,
        app_id: &str,
        nonce: &str,
    ) -> Result<VerifiedIdentity, IdpError>;
    /// A classic Graph access token, checked with `debug_token` then read with `/me`.
    async fn facebook_access_token(
        &self,
        token: &str,
        app_id: &str,
        app_secret: &str,
    ) -> Result<VerifiedIdentity, IdpError>;
}

/// The Sign in with Apple grant calls.
#[async_trait]
pub trait AppleGrants: Send + Sync {
    /// The refresh token of the code, encrypted; empty when off or failed (best effort).
    async fn exchange(&self, authorization_code: &str, client_id: &str) -> String;
    /// Gives the grant back to Apple; an error asks for a retry.
    async fn revoke(&self, refresh_token_enc: &str, client_id: &str) -> Result<(), IdpError>;
}

/// What the use cases hold of the providers.
pub struct Idp {
    pub settings: IdpSettings,
    pub verifier: Arc<dyn IdentityVerifier>,
    pub grants: Arc<dyn AppleGrants>,
}

/// The provider ids from `config.auth`.
#[derive(Debug, Clone, Default)]
pub struct IdpSettings {
    /// `GOOGLE_CLIENT_ID_IOS`, `_ANDROID`, `_WEB`, the non-empty ones.
    pub google_client_ids: Vec<String>,
    /// `APPLE_BUNDLE_ID`, `APPLE_SERVICES_ID`, the non-empty ones.
    pub apple_audiences: Vec<String>,
    /// `FACEBOOK_APP_ID`.
    pub facebook_app_id: String,
    /// `FACEBOOK_APP_SECRET`.
    pub facebook_secret: String,
}

/// The non-empty values.
pub fn non_empty_ids<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> Vec<String> {
    values
        .into_iter()
        .flatten()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

impl UseCases {
    /// A Google ID token.
    pub async fn verify_google(&self, id_token: &str) -> Result<VerifiedIdentity, AppError> {
        let s = &self.idp.settings;
        if s.google_client_ids.is_empty() {
            return Err(invalid_id_token());
        }
        self.idp
            .verifier
            .google(id_token, &s.google_client_ids)
            .await
            .map_err(|e| refused("google", &e))
    }

    /// An Apple identity token and its raw nonce.
    pub async fn verify_apple(
        &self,
        identity_token: &str,
        raw_nonce: &str,
    ) -> Result<VerifiedIdentity, AppError> {
        let s = &self.idp.settings;
        if s.apple_audiences.is_empty() {
            return Err(invalid_id_token());
        }
        self.idp
            .verifier
            .apple(identity_token, raw_nonce, &s.apple_audiences)
            .await
            .map_err(|e| refused("apple", &e))
    }

    /// A Facebook token of either kind: Limited Login needs a nonce, a classic access
    /// token the app secret.
    pub async fn verify_facebook(
        &self,
        token: &str,
        kind: FacebookTokenKind,
        nonce: &str,
    ) -> Result<VerifiedIdentity, AppError> {
        let s = &self.idp.settings;
        let app_id = s.facebook_app_id.as_str();
        if app_id.is_empty() {
            return Err(invalid_id_token());
        }
        let v = match kind {
            FacebookTokenKind::LimitedLogin => {
                if nonce.is_empty() {
                    return Err(invalid_id_token());
                }
                self.idp
                    .verifier
                    .facebook_limited(token, app_id, nonce)
                    .await
            }
            FacebookTokenKind::AccessToken => {
                if s.facebook_secret.is_empty() {
                    return Err(invalid_id_token());
                }
                self.idp
                    .verifier
                    .facebook_access_token(token, app_id, &s.facebook_secret)
                    .await
            }
        };
        v.map_err(|e| refused("facebook", &e))
    }
}

fn refused(provider: &str, e: &IdpError) -> AppError {
    tracing::debug!(provider, error = %e, "auth: identity token refused");
    invalid_id_token()
}

#[cfg(test)]
mod tests {
    use crate::app::IdpSettings;
    use crate::app::testing::Harness;
    use rb_kernel_core::enums::FacebookTokenKind;
    use rb_mod_auth_port::VerifiedIdentity;

    fn ident() -> VerifiedIdentity {
        VerifiedIdentity {
            subject: "s1".into(),
            email: Some("a@example.test".into()),
            email_verified: true,
            name: None,
            audience: String::new(),
        }
    }

    fn configured() -> IdpSettings {
        IdpSettings {
            google_client_ids: vec!["g".into()],
            apple_audiences: vec!["a".into()],
            facebook_app_id: "f".into(),
            facebook_secret: "sec".into(),
        }
    }

    fn invalid<T: std::fmt::Debug>(r: Result<T, rb_kernel_core::AppError>) {
        let e = r.unwrap_err();
        assert_eq!((e.status(), e.code()), (401, "INVALID_ID_TOKEN"));
    }

    #[tokio::test]
    async fn unconfigured_or_failed() {
        let off = Harness::new();
        *off.verifier.0.lock().unwrap() = Some(ident());
        invalid(off.cases.verify_google("t").await);
        invalid(off.cases.verify_apple("t", "n").await);
        invalid(
            off.cases
                .verify_facebook("t", FacebookTokenKind::AccessToken, "")
                .await,
        );

        let on = Harness::with(configured(), vec![]);
        invalid(on.cases.verify_google("t").await); // verifier fails
        invalid(on.cases.verify_apple("t", "n").await);
        invalid(
            on.cases
                .verify_facebook("t", FacebookTokenKind::AccessToken, "")
                .await,
        );
        *on.verifier.0.lock().unwrap() = Some(ident());
        assert_eq!(on.cases.verify_google("t").await.unwrap().subject, "s1");
        assert_eq!(on.cases.verify_apple("t", "n").await.unwrap().subject, "s1");
    }

    #[tokio::test]
    async fn facebook_kind_rules() {
        let mut s = configured();
        let h = Harness::with(s.clone(), vec![]);
        *h.verifier.0.lock().unwrap() = Some(ident());
        invalid(
            h.cases
                .verify_facebook("t", FacebookTokenKind::LimitedLogin, "")
                .await,
        );
        assert!(
            h.cases
                .verify_facebook("t", FacebookTokenKind::LimitedLogin, "n")
                .await
                .is_ok()
        );
        assert!(
            h.cases
                .verify_facebook("t", FacebookTokenKind::AccessToken, "")
                .await
                .is_ok()
        );
        s.facebook_secret.clear();
        let nosecret = Harness::with(s, vec![]);
        *nosecret.verifier.0.lock().unwrap() = Some(ident());
        invalid(
            nosecret
                .cases
                .verify_facebook("t", FacebookTokenKind::AccessToken, "")
                .await,
        );
        assert!(
            nosecret
                .cases
                .verify_facebook("t", FacebookTokenKind::LimitedLogin, "n")
                .await
                .is_ok()
        );
    }
}
