//! The token checks of each provider.

use async_trait::async_trait;
use rb_infra_security::sha256_hex;
use rb_mod_auth_port::VerifiedIdentity;
use serde::Deserialize;
use serde_json::Value;

use crate::app::{IdentityVerifier, IdpError as BoxError};

use super::jwks::{Claims, Jwks, audiences};
use super::{GOOGLE_ISSUERS, IdpEndpoints, IdpError, client};

/// The verifier over the providers' JWKS caches.
pub struct Verifier {
    google: Jwks,
    apple: Jwks,
    facebook: Jwks,
    apple_issuer: String,
    facebook_issuer: String,
    graph_base: String,
}

impl Default for Verifier {
    fn default() -> Self {
        Self::new()
    }
}

impl Verifier {
    /// The caches start empty; the first token of each provider fetches its keys.
    pub fn new() -> Self {
        Self::with_endpoints(&IdpEndpoints::default())
    }

    /// The same over other endpoints (test seam).
    pub fn with_endpoints(e: &IdpEndpoints) -> Self {
        Self {
            google: Jwks::new(e.google_certs_url.clone()),
            apple: Jwks::new(format!("{}/auth/keys", e.apple_base)),
            facebook: Jwks::new(format!(
                "{}/.well-known/oauth/openid/jwks/",
                e.facebook_base
            )),
            apple_issuer: e.apple_base.clone(),
            facebook_issuer: e.facebook_base.clone(),
            graph_base: e.graph_base.clone(),
        }
    }
}

/// A trimmed, lower-cased e-mail, `None` when absent or blank.
fn lower_email(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty()).then(|| s.to_lowercase())
}

/// A string claim as is.
fn string(v: Option<&Value>) -> Option<String> {
    v?.as_str().map(str::to_owned)
}

fn claim<'a>(c: &'a Claims, k: &str) -> &'a str {
    c.get(k).and_then(Value::as_str).unwrap_or_default()
}

#[async_trait]
impl IdentityVerifier for Verifier {
    async fn google(
        &self,
        id_token: &str,
        audiences_ok: &[String],
    ) -> Result<VerifiedIdentity, BoxError> {
        let c = self
            .google
            .verify(id_token, &GOOGLE_ISSUERS, audiences_ok)
            .await?;
        let sub = claim(&c, "sub");
        if sub.is_empty() {
            return Err(boxed("google: audience or subject"));
        }
        Ok(VerifiedIdentity {
            subject: sub.to_owned(),
            email: lower_email(c.get("email")),
            email_verified: c.get("email_verified") == Some(&Value::Bool(true)),
            name: string(c.get("name")),
            audience: String::new(),
        })
    }

    async fn apple(
        &self,
        identity_token: &str,
        raw_nonce: &str,
        audiences_ok: &[String],
    ) -> Result<VerifiedIdentity, BoxError> {
        let c = self
            .apple
            .verify(identity_token, &[self.apple_issuer.as_str()], audiences_ok)
            .await?;
        let sub = claim(&c, "sub");
        if sub.is_empty() || claim(&c, "nonce") != sha256_hex(raw_nonce.as_bytes()) {
            return Err(boxed("apple: bad nonce"));
        }
        let verified = matches!(c.get("email_verified"), Some(Value::Bool(true)))
            || matches!(c.get("email_verified"), Some(Value::String(s)) if s == "true");
        Ok(VerifiedIdentity {
            subject: sub.to_owned(),
            email: lower_email(c.get("email")),
            email_verified: verified,
            name: None,
            audience: audiences(&c).into_iter().next().unwrap_or_default(),
        })
    }

    async fn facebook_limited(
        &self,
        token: &str,
        app_id: &str,
        nonce: &str,
    ) -> Result<VerifiedIdentity, BoxError> {
        let c = self
            .facebook
            .verify(
                token,
                &[self.facebook_issuer.as_str()],
                &[app_id.to_owned()],
            )
            .await?;
        let sub = claim(&c, "sub");
        if sub.is_empty() || claim(&c, "nonce") != nonce {
            return Err(boxed("facebook: bad nonce"));
        }
        Ok(VerifiedIdentity {
            subject: sub.to_owned(),
            email: lower_email(c.get("email")),
            email_verified: false,
            name: string(c.get("given_name")),
            audience: String::new(),
        })
    }

    async fn facebook_access_token(
        &self,
        token: &str,
        app_id: &str,
        app_secret: &str,
    ) -> Result<VerifiedIdentity, BoxError> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct DebugData {
            is_valid: bool,
            app_id: String,
            user_id: String,
            expires_at: i64,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Debug {
            data: DebugData,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Me {
            id: String,
            email: String,
            first_name: String,
        }
        let app_token = format!("{app_id}|{app_secret}");
        let debug: Debug = graph(
            &self.graph_base,
            "/debug_token",
            &[("input_token", token), ("access_token", &app_token)],
        )
        .await?;
        let d = debug.data;
        if !d.is_valid || d.app_id != app_id || d.user_id.is_empty() {
            return Err(boxed("facebook: invalid token"));
        }
        if d.expires_at != 0 && d.expires_at <= chrono::Utc::now().timestamp() {
            return Err(boxed("facebook: expired"));
        }
        let me: Me = graph(
            &self.graph_base,
            "/me",
            &[("fields", "id,email,first_name"), ("access_token", token)],
        )
        .await?;
        if me.id != d.user_id {
            return Err(boxed("facebook: subject mismatch"));
        }
        Ok(VerifiedIdentity {
            subject: me.id,
            email: lower_email(Some(&Value::String(me.email))),
            email_verified: false,
            name: (!me.first_name.is_empty()).then_some(me.first_name),
            audience: String::new(),
        })
    }
}

/// A refusal as the trait answers it.
fn boxed(msg: impl Into<String>) -> BoxError {
    Box::new(IdpError::new(msg))
}

/// A Graph API GET: anything but 200 is an error.
async fn graph<T: serde::de::DeserializeOwned>(
    base: &str,
    path: &str,
    params: &[(&str, &str)],
) -> Result<T, BoxError> {
    let url = reqwest::Url::parse_with_params(&format!("{base}{path}"), params)
        .map_err(|e| IdpError::new(e.to_string()))?;
    let res = client().get(url).send().await?;
    if res.status() != reqwest::StatusCode::OK {
        return Err(boxed(format!("graph {}", res.status().as_u16())));
    }
    Ok(res.json().await?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use serde_json::json;

    use super::super::testidp::{FakeIdp, in_secs};
    use super::super::{APPLE_ISSUER, FACEBOOK_ISSUER};
    use super::*;

    fn verifier(idp: &FakeIdp) -> Verifier {
        Verifier {
            google: Jwks::new(&idp.url),
            apple: Jwks::new(&idp.url),
            facebook: Jwks::new(&idp.url),
            apple_issuer: APPLE_ISSUER.to_owned(),
            facebook_issuer: FACEBOOK_ISSUER.to_owned(),
            graph_base: String::new(),
        }
    }

    fn aud(a: &str) -> Vec<String> {
        vec![a.to_owned()]
    }

    #[tokio::test]
    async fn google_fields() {
        let idp = FakeIdp::start(&["g"]);
        let v = verifier(&idp);
        let t = idp.sign(
            "g",
            &json!({"iss": "accounts.google.com", "aud": "web", "sub": "g-1", "exp": in_secs(300),
                    "email": "  Ann@Example.COM ", "email_verified": true, "name": "Ann"}),
        );
        let id = v.google(&t, &aud("web")).await.unwrap();
        assert_eq!(id.subject, "g-1");
        assert_eq!(id.email.as_deref(), Some("ann@example.com"));
        assert!(id.email_verified);
        assert_eq!(id.name.as_deref(), Some("Ann"));
        assert_eq!(id.audience, "");

        // the https issuer is accepted too; a string email_verified is not "true"
        let t = idp.sign(
            "g",
            &json!({"iss": "https://accounts.google.com", "aud": "web", "sub": "g-2",
                    "exp": in_secs(300), "email": "b@x.io", "email_verified": "true"}),
        );
        let id = v.google(&t, &aud("web")).await.unwrap();
        assert!(!id.email_verified);

        let t = idp.sign(
            "g",
            &json!({"iss": "accounts.google.com", "aud": "web", "sub": "", "exp": in_secs(300)}),
        );
        assert!(v.google(&t, &aud("web")).await.is_err(), "empty sub");
        let t = idp.sign(
            "g",
            &json!({"iss": "accounts.google.com", "aud": "web", "exp": in_secs(300)}),
        );
        assert!(v.google(&t, &aud("web")).await.is_err(), "no sub");
    }

    #[tokio::test]
    async fn apple_nonce_and_audience() {
        let idp = FakeIdp::start(&["a"]);
        let v = verifier(&idp);
        let nonce = sha256_hex(b"raw-nonce");
        let mk = |ev: Value, nonce: &str| {
            idp.sign(
                "a",
                &json!({"iss": APPLE_ISSUER, "aud": ["com.app", "other"], "sub": "a-1",
                        "exp": in_secs(300), "nonce": nonce, "email": "A@B.co", "email_verified": ev}),
            )
        };
        let auds = vec!["com.app".to_owned(), "other".to_owned()];
        let id = v
            .apple(&mk(json!(true), &nonce), "raw-nonce", &auds)
            .await
            .unwrap();
        assert!(id.email_verified);
        assert_eq!(id.audience, "com.app", "the first aud");
        assert_eq!(id.email.as_deref(), Some("a@b.co"));
        assert_eq!(id.name, None);
        let id = v
            .apple(&mk(json!("true"), &nonce), "raw-nonce", &auds)
            .await
            .unwrap();
        assert!(id.email_verified, "the string true");
        let id = v
            .apple(&mk(json!("false"), &nonce), "raw-nonce", &auds)
            .await
            .unwrap();
        assert!(!id.email_verified);

        // the nonce claim must be hex sha256(rawNonce): the raw nonce itself is refused
        assert!(
            v.apple(&mk(json!(true), "raw-nonce"), "raw-nonce", &auds)
                .await
                .is_err()
        );
        assert!(
            v.apple(&mk(json!(true), &nonce), "other-raw", &auds)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn facebook_limited_rules() {
        let idp = FakeIdp::start(&["f"]);
        let v = verifier(&idp);
        let mk = |iss: &str, aud: &str, nonce: &str| {
            idp.sign(
                "f",
                &json!({"iss": iss, "aud": aud, "sub": "f-1", "exp": in_secs(300), "nonce": nonce,
                        "email": "F@x.io", "given_name": "Fay", "name": "Fay Full"}),
            )
        };
        let id = v
            .facebook_limited(&mk(FACEBOOK_ISSUER, "app-9", "n1"), "app-9", "n1")
            .await
            .unwrap();
        assert_eq!(id.subject, "f-1");
        assert_eq!(id.name.as_deref(), Some("Fay"), "given_name is the name");
        assert_eq!(id.email.as_deref(), Some("f@x.io"));
        assert!(!id.email_verified);
        assert!(
            v.facebook_limited(&mk("https://evil", "app-9", "n1"), "app-9", "n1")
                .await
                .is_err()
        );
        assert!(
            v.facebook_limited(&mk(FACEBOOK_ISSUER, "app-8", "n1"), "app-9", "n1")
                .await
                .is_err()
        );
        assert!(
            v.facebook_limited(&mk(FACEBOOK_ISSUER, "app-9", "n2"), "app-9", "n1")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn facebook_access_token_rules() {
        use super::super::testidp::FakeRoutes;
        // the token under test picks the answers: `ok`, `invalid`, `otherapp`, `expired`,
        // `nouser`, `mismatch`, `graph500`
        let graph = FakeRoutes::start(|_, path, _| {
            let q = |k: &str| {
                path.split_once('?')
                    .map(|(_, q)| q)
                    .unwrap_or_default()
                    .split('&')
                    .find_map(|p| p.strip_prefix(&format!("{k}=")).map(str::to_owned))
                    .unwrap_or_default()
            };
            if path.starts_with("/debug_token") {
                let (valid, app, user, exp) = match q("input_token").as_str() {
                    "invalid" => (false, "app-1", "u-1", 0),
                    "otherapp" => (true, "app-2", "u-1", 0),
                    "expired" => (true, "app-1", "u-1", 1),
                    "nouser" => (true, "app-1", "", 0),
                    "mismatch" => (true, "app-1", "u-1", 0),
                    "graph500" => return (500, "{}".to_owned()),
                    _ => (true, "app-1", "u-1", 0),
                };
                (
                    200,
                    json!({"data": {"is_valid": valid, "app_id": app, "user_id": user, "expires_at": exp}}).to_string(),
                )
            } else if q("access_token") == "mismatch" {
                (
                    200,
                    json!({"id": "u-other", "email": "m@x.io", "first_name": "M"}).to_string(),
                )
            } else {
                (
                    200,
                    json!({"id": "u-1", "email": "U@X.io", "first_name": "Una"}).to_string(),
                )
            }
        });
        let v = Verifier::with_endpoints(&IdpEndpoints {
            graph_base: graph.url.clone(),
            ..IdpEndpoints::default()
        });
        let id = v.facebook_access_token("ok", "app-1", "sec").await.unwrap();
        assert_eq!(id.subject, "u-1");
        assert_eq!(id.email.as_deref(), Some("u@x.io"), "email is lowercased");
        assert_eq!(id.name.as_deref(), Some("Una"));
        assert!(!id.email_verified, "a Facebook email is never verified");
        // the app token is `<app id>|<secret>`
        assert!(graph.seen.lock().unwrap()[0].contains("access_token=app-1"));
        for bad in [
            "invalid", "otherapp", "expired", "nouser", "mismatch", "graph500",
        ] {
            assert!(
                v.facebook_access_token(bad, "app-1", "sec").await.is_err(),
                "{bad} is refused"
            );
        }
    }
}
