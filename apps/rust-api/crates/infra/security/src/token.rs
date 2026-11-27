//! Access tokens: RS256 JWT, claims and lifetimes.
//!
//! Wire format: header `alg=RS256`; claims `iss="api"`,
//! `sub`, `aud` (one-element array, also for a single audience), `jti`, `iat`, `exp`
//! (NumericDate, whole seconds), `sid` (omitted when empty). `Parse` requires RS256, the issuer,
//! the audience asked for and an `exp`, with zero leeway. Keys are base64 of the PEM (PKCS#1 or
//! PKCS#8 private, PKIX or PKCS#1 public).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

/// Audience of member tokens.
pub const AUDIENCE_MEMBER: &str = "member";
/// Audience of admin tokens.
pub const AUDIENCE_ADMIN: &str = "admin";

const ISSUER: &str = "api";

/// Why a token or a key was refused.
#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    /// Malformed, wrong signature, algorithm, issuer or audience.
    #[error("token: invalid")]
    Invalid,
    /// Signature and audience are right but `exp` is past.
    #[error("token: expired")]
    Expired,
    /// `issue` on a verify-only provider.
    #[error("jwt: no private key")]
    NoPrivateKey,
    /// A key that does not decode or parse.
    #[error("jwt: {0}")]
    Key(String),
    /// Signing failed.
    #[error("jwt: sign: {0}")]
    Sign(String),
}

/// The fields of an access token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claims {
    /// User id or admin id.
    pub subject: String,
    pub session_id: String,
    pub audience: String,
    /// Token id (`jti`); `issue` fills a UUID v7 when empty.
    pub id: String,
    pub issued_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl Claims {
    /// Claims to issue: subject, session and audience; the rest is filled by `issue`.
    pub fn new(subject: impl Into<String>, session_id: impl Into<String>, audience: &str) -> Self {
        Self {
            subject: subject.into(),
            session_id: session_id.into(),
            audience: audience.to_owned(),
            id: String::new(),
            issued_at: None,
            expires_at: None,
        }
    }
}

/// A signed token and its expiry.
#[derive(Debug, Clone)]
pub struct Token {
    pub value: String,
    pub expires_at: DateTime<Utc>,
}

/// Signs and verifies access tokens.
pub trait TokenProvider: Send + Sync {
    /// Signs `claims` for `ttl`.
    fn issue(&self, claims: Claims, ttl: Duration) -> Result<Token, TokenError>;
    /// Verifies the signature, the expiry and that the audience is `audience`.
    fn parse(&self, token: &str, audience: &str) -> Result<Claims, TokenError>;
}

#[derive(Serialize, Deserialize)]
struct Wire {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    sid: String,
    iss: String,
    #[serde(default)]
    sub: String,
    #[serde(default, deserialize_with = "one_or_many")]
    aud: Vec<String>,
    #[serde(default)]
    jti: String,
    #[serde(default)]
    iat: Option<i64>,
    exp: i64,
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        One(String),
        Many(Vec<String>),
    }
    Ok(match V::deserialize(d)? {
        V::One(s) => vec![s],
        V::Many(v) => v,
    })
}

/// The RS256 [`TokenProvider`].
pub struct JwtProvider {
    private: Option<EncodingKey>,
    public: DecodingKey,
}

impl std::fmt::Debug for JwtProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JwtProvider")
            .field("can_issue", &self.private.is_some())
            .finish_non_exhaustive()
    }
}

fn pem(b64: &str, what: &str) -> Result<Vec<u8>, TokenError> {
    STANDARD
        .decode(b64.trim())
        .map_err(|e| TokenError::Key(format!("{what}: {e}")))
}

impl JwtProvider {
    /// Reads the base64 PEM keys; an empty private key gives a verify-only provider.
    pub fn new(private_b64: &str, public_b64: &str) -> Result<Self, TokenError> {
        if public_b64.trim().is_empty() {
            return Err(TokenError::Key("JWT_PUBLIC_KEY is empty".into()));
        }
        let public = DecodingKey::from_rsa_pem(&pem(public_b64, "public key")?)
            .map_err(|e| TokenError::Key(format!("public key: {e}")))?;
        let private = if private_b64.trim().is_empty() {
            None
        } else {
            Some(
                EncodingKey::from_rsa_pem(&pem(private_b64, "private key")?)
                    .map_err(|e| TokenError::Key(format!("private key: {e}")))?,
            )
        };
        Ok(Self { private, public })
    }
}

impl TokenProvider for JwtProvider {
    fn issue(&self, claims: Claims, ttl: Duration) -> Result<Token, TokenError> {
        let key = self.private.as_ref().ok_or(TokenError::NoPrivateKey)?;
        // NumericDate is whole seconds: truncate.
        let now = Utc::now();
        let exp = now + ttl;
        let id = if claims.id.is_empty() {
            rb_kernel_core::ids::new_string()
        } else {
            claims.id
        };
        let wire = Wire {
            sid: claims.session_id,
            iss: ISSUER.to_owned(),
            sub: claims.subject,
            aud: vec![claims.audience],
            jti: id,
            iat: Some(now.timestamp()),
            exp: exp.timestamp(),
        };
        let value = jsonwebtoken::encode(&Header::new(Algorithm::RS256), &wire, key)
            .map_err(|e| TokenError::Sign(e.to_string()))?;
        Ok(Token {
            value,
            expires_at: exp,
        })
    }

    fn parse(&self, token: &str, audience: &str) -> Result<Claims, TokenError> {
        let mut v = Validation::new(Algorithm::RS256);
        v.leeway = 0;
        v.set_audience(&[audience]);
        v.set_issuer(&[ISSUER]);
        v.set_required_spec_claims(&["exp", "aud", "iss"]);
        let data =
            jsonwebtoken::decode::<Wire>(token, &self.public, &v).map_err(|e| match e.kind() {
                ErrorKind::ExpiredSignature => TokenError::Expired,
                _ => TokenError::Invalid,
            })?;
        let w = data.claims;
        Ok(Claims {
            subject: w.sub,
            session_id: w.sid,
            audience: audience.to_owned(),
            id: w.jti,
            issued_at: w.iat.and_then(|s| DateTime::from_timestamp(s, 0)),
            expires_at: DateTime::from_timestamp(w.exp, 0),
        })
    }
}
