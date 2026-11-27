//! A provider's JSON Web Key Set behind a cache: keys are kept [`JWKS_CACHE_TTL`], an unknown `kid`
//! refetches at most once per [`JWKS_REFETCH_INTERVAL`], and a known key outlives a provider outage
//! (the stale key keeps serving).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{IdpError, client};

/// How long fetched keys are trusted before a refetch.
pub const JWKS_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// The floor between two fetches, so unknown `kid`s cannot hammer the provider.
pub const JWKS_REFETCH_INTERVAL: Duration = Duration::from_secs(60);

pub(super) type Claims = Map<String, Value>;

#[derive(Default)]
struct State {
    /// `None` until the first successful fetch.
    keys: Option<HashMap<String, DecodingKey>>,
    fetched_at: Option<Instant>,
    attempted_at: Option<Instant>,
}

/// One provider's keys.
pub(super) struct Jwks {
    url: String,
    state: Mutex<State>,
}

#[derive(Deserialize)]
struct KeySet {
    #[serde(default)]
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    #[serde(default)]
    kid: String,
    #[serde(default)]
    kty: String,
    #[serde(default)]
    n: String,
    #[serde(default)]
    e: String,
}

fn elapsed_below(at: Option<Instant>, d: Duration) -> bool {
    at.is_some_and(|t| t.elapsed() < d)
}

impl Jwks {
    pub(super) fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            state: Mutex::new(State::default()),
        }
    }

    fn cached(&self, kid: &str) -> Option<DecodingKey> {
        let s = self.state.lock().ok()?;
        s.keys.as_ref().and_then(|k| k.get(kid)).cloned()
    }

    /// The key of `kid`, fetching the set when it is unknown or older than the TTL.
    async fn key(&self, kid: &str) -> Result<DecodingKey, IdpError> {
        let known = {
            let mut s = self
                .state
                .lock()
                .map_err(|_| IdpError::new("jwks: poisoned"))?;
            let known = s.keys.as_ref().and_then(|k| k.get(kid)).cloned();
            if let Some(k) = &known
                && elapsed_below(s.fetched_at, JWKS_CACHE_TTL)
            {
                return Ok(k.clone());
            }
            if s.keys.is_some() && elapsed_below(s.attempted_at, JWKS_REFETCH_INTERVAL) {
                return known.ok_or_else(|| IdpError::new(format!("jwks: unknown kid {kid:?}")));
            }
            s.attempted_at = Some(Instant::now());
            known
        };
        match self.fetch().await {
            Ok(keys) => {
                if let Ok(mut s) = self.state.lock() {
                    s.keys = Some(keys);
                    s.fetched_at = Some(Instant::now());
                }
            }
            // The provider is down: keep serving the stale key.
            Err(e) => return known.ok_or(e),
        }
        self.cached(kid)
            .ok_or_else(|| IdpError::new(format!("jwks: unknown kid {kid:?}")))
    }

    async fn fetch(&self) -> Result<HashMap<String, DecodingKey>, IdpError> {
        let res = client().get(&self.url).send().await?;
        if res.status() != reqwest::StatusCode::OK {
            return Err(IdpError::new(format!(
                "jwks: {} answered {}",
                self.url,
                res.status().as_u16()
            )));
        }
        let set: KeySet = res.json().await?;
        Ok(set
            .keys
            .into_iter()
            .filter(|k| k.kty == "RSA")
            .filter_map(|k| {
                DecodingKey::from_rsa_components(&k.n, &k.e)
                    .ok()
                    .map(|d| (k.kid, d))
            })
            .collect())
    }

    /// Checks an RS256 token signed by one of the keys: issuer one of `issuers`, `exp` required and
    /// in the future (no leeway), and at least one `aud` in `audiences`.
    pub(super) async fn verify(
        &self,
        token: &str,
        issuers: &[&str],
        audiences: &[String],
    ) -> Result<Claims, IdpError> {
        let header = jsonwebtoken::decode_header(token)?;
        if header.alg != Algorithm::RS256 {
            return Err(IdpError::new("jwks: algorithm not accepted"));
        }
        let key = self.key(header.kid.as_deref().unwrap_or_default()).await?;
        let mut v = Validation::new(Algorithm::RS256);
        v.leeway = 0;
        v.validate_nbf = true;
        v.set_issuer(issuers);
        v.set_audience(audiences);
        v.set_required_spec_claims(&["exp", "iss", "aud"]);
        let data = jsonwebtoken::decode::<Claims>(token, &key, &v)?;
        Ok(data.claims)
    }
}

/// The token's audiences: a string or an array of strings.
pub(super) fn audiences(claims: &Claims) -> Vec<String> {
    match claims.get("aud") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use jsonwebtoken::Algorithm;
    use serde_json::json;

    use super::super::testidp::{FakeIdp, in_secs};
    use super::*;

    const ISS: &str = "https://issuer.test";
    const AUD: &str = "client-1";

    fn claims() -> Value {
        json!({"iss": ISS, "aud": AUD, "sub": "s1", "exp": in_secs(300)})
    }

    fn auds() -> Vec<String> {
        vec![AUD.to_owned()]
    }

    /// Pretends the last fetch happened `ago` ago.
    fn age(jwks: &Jwks, ago: Duration) {
        let mut s = jwks.state.lock().unwrap();
        let at = Instant::now().checked_sub(ago).unwrap();
        s.fetched_at = Some(at);
        s.attempted_at = Some(at);
    }

    #[tokio::test]
    async fn cache_ttl_and_refetch_floor() {
        let idp = FakeIdp::start(&["k1"]);
        let jwks = Jwks::new(&idp.url);
        let t = idp.sign("k1", &claims());
        jwks.verify(&t, &[ISS], &auds()).await.unwrap();
        jwks.verify(&t, &[ISS], &auds()).await.unwrap();
        assert_eq!(idp.hits.load(Ordering::SeqCst), 1, "known kid: from cache");

        let unknown = idp.sign("nope", &claims());
        for _ in 0..3 {
            assert!(jwks.verify(&unknown, &[ISS], &auds()).await.is_err());
        }
        assert_eq!(
            idp.hits.load(Ordering::SeqCst),
            1,
            "unknown kid inside the floor does not refetch"
        );

        age(&jwks, JWKS_REFETCH_INTERVAL + Duration::from_secs(1));
        assert!(jwks.verify(&unknown, &[ISS], &auds()).await.is_err());
        assert_eq!(
            idp.hits.load(Ordering::SeqCst),
            2,
            "past the floor: one refetch"
        );
        assert!(jwks.verify(&unknown, &[ISS], &auds()).await.is_err());
        assert_eq!(
            idp.hits.load(Ordering::SeqCst),
            2,
            "then the floor holds again"
        );

        age(&jwks, JWKS_CACHE_TTL + Duration::from_secs(1));
        jwks.verify(&t, &[ISS], &auds()).await.unwrap();
        assert_eq!(
            idp.hits.load(Ordering::SeqCst),
            3,
            "past the TTL: refetched"
        );
    }

    #[tokio::test]
    async fn stale_key_on_outage() {
        let idp = FakeIdp::start(&["k1"]);
        let jwks = Jwks::new(&idp.url);
        let t = idp.sign("k1", &claims());
        jwks.verify(&t, &[ISS], &auds()).await.unwrap();
        idp.up.store(false, Ordering::SeqCst);
        age(&jwks, JWKS_CACHE_TTL + Duration::from_secs(1));
        jwks.verify(&t, &[ISS], &auds())
            .await
            .expect("the stale known key keeps serving");
        // An unknown kid during the outage has no stale key to fall back on.
        age(&jwks, JWKS_REFETCH_INTERVAL + Duration::from_secs(1));
        assert!(
            jwks.verify(&idp.sign("other", &claims()), &[ISS], &auds())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn verify_rules() {
        let idp = FakeIdp::start(&["k1"]);
        let jwks = Jwks::new(&idp.url);
        let ok = idp.sign("k1", &claims());
        let got = jwks.verify(&ok, &[ISS, "other"], &auds()).await.unwrap();
        assert_eq!(got.get("sub").and_then(Value::as_str), Some("s1"));

        let hs = idp.sign_with(Algorithm::HS256, "k1", &claims());
        assert!(
            jwks.verify(&hs, &[ISS], &auds()).await.is_err(),
            "non-RS256"
        );

        let wrong_iss = idp.sign(
            "k1",
            &json!({"iss": "https://evil", "aud": AUD, "exp": in_secs(300)}),
        );
        assert!(
            jwks.verify(&wrong_iss, &[ISS], &auds()).await.is_err(),
            "issuer"
        );

        let no_exp = idp.sign("k1", &json!({"iss": ISS, "aud": AUD}));
        assert!(
            jwks.verify(&no_exp, &[ISS], &auds()).await.is_err(),
            "missing exp"
        );

        let expired = idp.sign("k1", &json!({"iss": ISS, "aud": AUD, "exp": in_secs(-5)}));
        assert!(
            jwks.verify(&expired, &[ISS], &auds()).await.is_err(),
            "expired"
        );

        let other_aud = idp.sign(
            "k1",
            &json!({"iss": ISS, "aud": "someone", "exp": in_secs(300)}),
        );
        assert!(
            jwks.verify(&other_aud, &[ISS], &auds()).await.is_err(),
            "audience"
        );

        let arr = idp.sign(
            "k1",
            &json!({"iss": ISS, "aud": ["x", AUD], "exp": in_secs(300)}),
        );
        assert!(
            jwks.verify(&arr, &[ISS], &auds()).await.is_ok(),
            "one aud of an array"
        );
        assert_eq!(
            audiences(&jwks.verify(&arr, &[ISS], &auds()).await.unwrap()),
            vec!["x".to_owned(), AUD.to_owned()]
        );
    }
}
