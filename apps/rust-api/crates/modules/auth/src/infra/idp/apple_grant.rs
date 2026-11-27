//! Sign in with Apple grants: the authorization code is exchanged for a refresh
//! token, stored encrypted, and revoked when the account is deleted. Off (every call a no-op) until
//! `APPLE_TEAM_ID`, `APPLE_KEY_ID` and `APPLE_PRIVATE_KEY` are set.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use rb_infra_security::Cipher;
use serde::{Deserialize, Serialize};

use async_trait::async_trait;

use super::{APPLE_ISSUER, IdpError, client};
use crate::app::{AppleGrants, IdpError as BoxError};

/// The lifetime of the client-secret JWT.
pub const CLIENT_SECRET_TTL: Duration = Duration::from_secs(5 * 60);

/// The Sign in with Apple key of the team.
#[derive(Clone, Default)]
pub struct AppleKey {
    pub team_id: String,
    pub key_id: String,
    /// The .p8 PEM, or base64 of it.
    pub private_key: String,
}

/// The code exchange and revoke calls.
pub struct AppleSignIn {
    key: AppleKey,
    cipher: Arc<dyn Cipher>,
    base: String,
}

#[derive(Serialize)]
struct SecretClaims<'a> {
    iss: &'a str,
    iat: i64,
    exp: i64,
    aud: [&'a str; 1],
    sub: &'a str,
}

impl AppleSignIn {
    pub fn new(key: AppleKey, cipher: Arc<dyn Cipher>) -> Self {
        Self::with_base(key, cipher, APPLE_ISSUER)
    }

    /// The same against another Apple host (test seam).
    pub fn with_base(key: AppleKey, cipher: Arc<dyn Cipher>, base: impl Into<String>) -> Self {
        Self {
            key,
            cipher,
            base: base.into(),
        }
    }

    fn configured(&self) -> bool {
        !self.key.team_id.is_empty()
            && !self.key.key_id.is_empty()
            && !self.key.private_key.is_empty()
    }
}

#[async_trait]
impl AppleGrants for AppleSignIn {
    /// Trades the code for a refresh token and answers it encrypted; empty when Apple is not
    /// configured or any step fails (best effort, logged).
    async fn exchange(&self, authorization_code: &str, client_id: &str) -> String {
        if !self.configured() {
            return String::new();
        }
        match self.try_exchange(authorization_code, client_id).await {
            Ok(enc) => enc,
            Err(e) => {
                tracing::warn!(error = %e, "apple_code_exchange_failed");
                String::new()
            }
        }
    }

    /// Gives the grant back to Apple; a no-op when Apple is not configured. An error asks the
    /// caller (the `users.revoke-apple-grant` job) to retry.
    async fn revoke(&self, refresh_token_enc: &str, client_id: &str) -> Result<(), BoxError> {
        if !self.configured() {
            return Ok(());
        }
        Ok(self.try_revoke(refresh_token_enc, client_id).await?)
    }
}

impl AppleSignIn {
    async fn try_exchange(&self, code: &str, client_id: &str) -> Result<String, IdpError> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Body {
            refresh_token: String,
        }
        let secret = self.client_secret(client_id)?;
        let res = client()
            .post(format!("{}/auth/token", self.base))
            .form(&[
                ("client_id", client_id),
                ("client_secret", &secret),
                ("code", code),
                ("grant_type", "authorization_code"),
            ])
            .send()
            .await?;
        if res.status() != reqwest::StatusCode::OK {
            return Err(IdpError::new(format!("status {}", res.status().as_u16())));
        }
        // An unreadable body or no refresh token is no grant, not logged.
        let Ok(body) = res.json::<Body>().await else {
            return Ok(String::new());
        };
        if body.refresh_token.is_empty() {
            return Ok(String::new());
        }
        self.cipher
            .encrypt(&body.refresh_token)
            .map_err(|e| IdpError::new(e.to_string()))
    }

    async fn try_revoke(&self, refresh_token_enc: &str, client_id: &str) -> Result<(), IdpError> {
        let token = self
            .cipher
            .decrypt(refresh_token_enc)
            .map_err(|e| IdpError::new(e.to_string()))?;
        let secret = self.client_secret(client_id)?;
        let res = client()
            .post(format!("{}/auth/revoke", self.base))
            .form(&[
                ("client_id", client_id),
                ("client_secret", secret.as_str()),
                ("token", token.as_str()),
                ("token_type_hint", "refresh_token"),
            ])
            .send()
            .await?;
        if res.status() != reqwest::StatusCode::OK {
            return Err(IdpError::new(format!(
                "apple revoke failed with status {}",
                res.status().as_u16()
            )));
        }
        Ok(())
    }

    /// The ES256 client secret: `iss` team, `sub` client id, `aud` Apple, 5 minutes, `kid` header.
    fn client_secret(&self, client_id: &str) -> Result<String, IdpError> {
        let key = parse_p8(&self.key.private_key)?;
        let now = chrono::Utc::now().timestamp();
        let ttl = i64::try_from(CLIENT_SECRET_TTL.as_secs()).unwrap_or(300);
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(self.key.key_id.clone());
        let claims = SecretClaims {
            iss: &self.key.team_id,
            iat: now,
            exp: now + ttl,
            aud: [self.base.as_str()],
            sub: client_id,
        };
        Ok(jsonwebtoken::encode(&header, &claims, &key)?)
    }
}

/// The EC key of a.p8: PEM as is, or base64 of the PEM.
fn parse_p8(raw: &str) -> Result<EncodingKey, IdpError> {
    let text = if raw.contains("BEGIN") {
        raw.to_owned()
    } else {
        let bytes = STANDARD
            .decode(raw.trim())
            .map_err(|e| IdpError::new(format!("APPLE_PRIVATE_KEY: {e}")))?;
        String::from_utf8(bytes).map_err(|e| IdpError::new(format!("APPLE_PRIVATE_KEY: {e}")))?
    };
    EncodingKey::from_ec_pem(text.as_bytes())
        .map_err(|e| IdpError::new(format!("APPLE_PRIVATE_KEY: {e}")))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::process::{Command, Stdio};

    use jsonwebtoken::{DecodingKey, Validation};
    use rb_infra_security::CryptoError;
    use serde_json::Value;

    use super::*;

    struct Reverse;
    impl Cipher for Reverse {
        fn encrypt(&self, p: &str) -> Result<String, CryptoError> {
            Ok(p.chars().rev().collect())
        }
        fn decrypt(&self, c: &str) -> Result<String, CryptoError> {
            Ok(c.chars().rev().collect())
        }
    }

    fn run(args: &[&str], stdin: Option<&str>) -> String {
        use std::io::Write;
        let mut c = Command::new("openssl")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(s) = stdin {
            c.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        }
        let out = c.wait_with_output().unwrap();
        assert!(out.status.success(), "openssl {args:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// A P-256 .p8 (PKCS#8 PEM) and its public PEM.
    fn p8() -> (String, String) {
        let ec = run(
            &["ecparam", "-genkey", "-name", "prime256v1", "-noout"],
            None,
        );
        let pkcs8 = run(&["pkcs8", "-topk8", "-nocrypt"], Some(&ec));
        let public = run(&["ec", "-pubout"], Some(&ec));
        (pkcs8, public)
    }

    fn signin(key: AppleKey) -> AppleSignIn {
        AppleSignIn::new(key, Arc::new(Reverse))
    }

    #[tokio::test]
    async fn unconfigured_noop() {
        let (pem, _) = p8();
        for key in [
            AppleKey::default(),
            AppleKey {
                team_id: "T".into(),
                key_id: "K".into(),
                private_key: String::new(),
            },
            AppleKey {
                team_id: String::new(),
                key_id: "K".into(),
                private_key: pem.clone(),
            },
            AppleKey {
                team_id: "T".into(),
                key_id: String::new(),
                private_key: pem,
            },
        ] {
            let a = signin(key);
            assert_eq!(a.exchange("code", "com.app").await, "");
            assert!(a.revoke("enc", "com.app").await.is_ok());
        }
    }

    #[test]
    fn client_secret_claims() {
        let (pem, public) = p8();
        let key = AppleKey {
            team_id: "TEAM1".into(),
            key_id: "KEY1".into(),
            private_key: pem.clone(),
        };
        let t = signin(key).client_secret("com.app").unwrap();
        let header = jsonwebtoken::decode_header(&t).unwrap();
        assert_eq!(header.alg, Algorithm::ES256);
        assert_eq!(header.kid.as_deref(), Some("KEY1"));
        let mut v = Validation::new(Algorithm::ES256);
        v.set_audience(&[APPLE_ISSUER]);
        let c = jsonwebtoken::decode::<Value>(
            &t,
            &DecodingKey::from_ec_pem(public.as_bytes()).unwrap(),
            &v,
        )
        .unwrap()
        .claims;
        assert_eq!(c["iss"], "TEAM1");
        assert_eq!(c["sub"], "com.app");
        assert_eq!(c["aud"], serde_json::json!([APPLE_ISSUER]));
        assert_eq!(c["exp"].as_i64().unwrap() - c["iat"].as_i64().unwrap(), 300);

        // the key may also come as base64 of the PEM; garbage is refused
        let b64 = STANDARD.encode(pem.as_bytes());
        assert!(parse_p8(&b64).is_ok());
        assert!(parse_p8(&pem).is_ok());
        assert!(parse_p8("not a key").is_err());
    }

    #[tokio::test]
    async fn exchange_encrypts() {
        use super::super::testidp::FakeRoutes;
        let apple = FakeRoutes::start(|_, path, body| {
            assert_eq!(path, "/auth/token");
            if body.contains("code=nogrant") {
                (200, "{}".to_owned())
            } else if body.contains("code=garbage") {
                (200, "not json".to_owned())
            } else if body.contains("code=denied") {
                (400, r#"{"error":"invalid_grant"}"#.to_owned())
            } else {
                (200, r#"{"refresh_token":"rt-abc"}"#.to_owned())
            }
        });
        let (pem, _) = p8();
        let key = AppleKey {
            team_id: "TEAM1".into(),
            key_id: "KEY1".into(),
            private_key: pem,
        };
        let a = AppleSignIn::with_base(key, Arc::new(Reverse), apple.url.clone());
        // the refresh token comes back encrypted (the test cipher reverses it)
        assert_eq!(a.exchange("good", "com.app").await, "cba-tr");
        let sent = apple.seen.lock().unwrap()[0].clone();
        for part in [
            "client_id=com.app",
            "code=good",
            "grant_type=authorization_code",
            "client_secret=",
        ] {
            assert!(sent.contains(part), "{part} in {sent}");
        }
        // no refresh token, an unreadable body and a non-200 are no grant
        for code in ["nogrant", "garbage", "denied"] {
            assert_eq!(a.exchange(code, "com.app").await, "", "{code}");
        }
    }
}
