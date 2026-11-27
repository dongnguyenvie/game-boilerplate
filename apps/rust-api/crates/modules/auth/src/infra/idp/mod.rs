//! The identity providers: the JWKS cache, the Google / Apple / Facebook token verifiers and the
//! Sign in with Apple grants (code exchange, revoke). Every call goes to a fixed provider endpoint
//! (no `safeget` needed) through one client capped at 8 s.

mod apple_grant;
mod jwks;
#[cfg(test)]
mod testidp;
mod verifier;

pub use apple_grant::{AppleKey, AppleSignIn};
pub use verifier::Verifier;

use std::sync::LazyLock;
use std::time::Duration;

/// The bound of every provider call.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(8);

/// The issuer of Apple identity tokens and the audience of the Apple client secret.
pub const APPLE_ISSUER: &str = "https://appleid.apple.com";
/// The issuer of Facebook Limited Login tokens.
pub const FACEBOOK_ISSUER: &str = "https://www.facebook.com";
/// The Graph API base of the classic access-token check.
pub const GRAPH_URL: &str = "https://graph.facebook.com";
/// Google's signing keys for ID tokens.
pub const GOOGLE_CERTS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
/// The issuers Google signs with (`idtoken.Validate` accepts both).
pub const GOOGLE_ISSUERS: [&str; 2] = ["accounts.google.com", "https://accounts.google.com"];

/// The provider endpoints; the defaults are the real ones, a booted-app test points them at a
/// fake IdP (config `IDP_*`). The issuers of the tokens stay the real constants only
/// when no override is set: an override replaces the issuer too, so a fake IdP signs for itself.
#[derive(Debug, Clone)]
pub struct IdpEndpoints {
    pub google_certs_url: String,
    /// Apple issuer, token and revoke host, and the `aud` of the client secret.
    pub apple_base: String,
    pub facebook_base: String,
    pub graph_base: String,
}

impl Default for IdpEndpoints {
    fn default() -> Self {
        Self {
            google_certs_url: GOOGLE_CERTS_URL.to_owned(),
            apple_base: APPLE_ISSUER.to_owned(),
            facebook_base: FACEBOOK_ISSUER.to_owned(),
            graph_base: GRAPH_URL.to_owned(),
        }
    }
}

/// The shared provider client.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .build()
        .unwrap_or_default()
});

fn client() -> &'static reqwest::Client {
    &CLIENT
}

/// A provider failure (boxed into `app::IdpError` at the trait boundary).
#[derive(Debug)]
pub(crate) struct IdpError(pub String);

impl std::fmt::Display for IdpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for IdpError {}

impl IdpError {
    pub(crate) fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl From<reqwest::Error> for IdpError {
    fn from(e: reqwest::Error) -> Self {
        Self(e.to_string())
    }
}

impl From<jsonwebtoken::errors::Error> for IdpError {
    fn from(e: jsonwebtoken::errors::Error) -> Self {
        Self(e.to_string())
    }
}
