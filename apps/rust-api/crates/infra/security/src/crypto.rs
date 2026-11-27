//! Field encryption (AES-256-GCM) and digest helpers.
//!
//! Compatibility: key `APP_ENCRYPTION_KEY` = base64 of 32 bytes; nonce (iv) 12 random bytes; tag
//! 16 bytes; stored as `base64(iv):base64(tag):base64(ciphertext)` with padded standard base64.
//! The sealed output is `ciphertext || tag`, split into those two fields. No additional data.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

const IV_LEN: usize = 12;
const TAG_LEN: usize = 16;

/// Why a cipher call failed.
#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    /// `APP_ENCRYPTION_KEY` is not set (`openssl rand -base64 32`).
    #[error("crypto: APP_ENCRYPTION_KEY is not set (openssl rand -base64 32)")]
    NoKey,
    /// Not `iv:tag:body`, or a part has the wrong length.
    #[error("crypto: malformed ciphertext")]
    Malformed,
    /// Wrong key or tampered value.
    #[error("crypto: decryption failed")]
    Decryption,
    /// A key that is not base64 of 32 bytes.
    #[error("crypto: APP_ENCRYPTION_KEY {0}")]
    Key(String),
}

/// Encrypts short strings (TOTP secrets, tokens) for storage.
pub trait Cipher: Send + Sync {
    fn encrypt(&self, plaintext: &str) -> Result<String, CryptoError>;
    fn decrypt(&self, ciphertext: &str) -> Result<String, CryptoError>;
}

/// The AES-256-GCM [`Cipher`]. Without a key every call fails with [`CryptoError::NoKey`], so the
/// app boots without one outside production and only the first use fails.
pub struct AesGcmCipher {
    aead: Option<Aes256Gcm>,
}

impl std::fmt::Debug for AesGcmCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AesGcmCipher")
            .field("keyed", &self.aead.is_some())
            .finish()
    }
}

impl AesGcmCipher {
    /// Reads a base64 32-byte key; an empty key gives a cipher that refuses with `NoKey`.
    pub fn new(key_b64: &str) -> Result<Self, CryptoError> {
        if key_b64.trim().is_empty() {
            return Ok(Self { aead: None });
        }
        let key = B64
            .decode(key_b64.trim())
            .map_err(|e| CryptoError::Key(e.to_string()))?;
        if key.len() != 32 {
            return Err(CryptoError::Key(format!(
                "must decode to 32 bytes (got {})",
                key.len()
            )));
        }
        let aead = Aes256Gcm::new_from_slice(&key).map_err(|e| CryptoError::Key(e.to_string()))?;
        Ok(Self { aead: Some(aead) })
    }
}

impl Cipher for AesGcmCipher {
    fn encrypt(&self, plaintext: &str) -> Result<String, CryptoError> {
        let aead = self.aead.as_ref().ok_or(CryptoError::NoKey)?;
        let mut iv = [0u8; IV_LEN];
        rand::fill(&mut iv[..]);
        let nonce = Nonce::try_from(&iv[..]).map_err(|_| CryptoError::Malformed)?;
        let sealed = aead
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|_| CryptoError::Decryption)?;
        let (body, tag) = sealed.split_at(sealed.len() - TAG_LEN);
        Ok(format!(
            "{}:{}:{}",
            B64.encode(iv),
            B64.encode(tag),
            B64.encode(body)
        ))
    }

    fn decrypt(&self, ciphertext: &str) -> Result<String, CryptoError> {
        let aead = self.aead.as_ref().ok_or(CryptoError::NoKey)?;
        let parts: Vec<&str> = ciphertext.split(':').collect();
        if parts.len() != 3 {
            return Err(CryptoError::Malformed);
        }
        let dec = |s: &str| B64.decode(s).map_err(|_| CryptoError::Malformed);
        let (iv, tag, mut body) = (dec(parts[0])?, dec(parts[1])?, dec(parts[2])?);
        if iv.len() != IV_LEN || tag.len() != TAG_LEN {
            return Err(CryptoError::Malformed);
        }
        body.extend_from_slice(&tag);
        let nonce = Nonce::try_from(&iv[..]).map_err(|_| CryptoError::Malformed)?;
        let plain = aead
            .decrypt(&nonce, body.as_slice())
            .map_err(|_| CryptoError::Decryption)?;
        String::from_utf8(plain).map_err(|_| CryptoError::Decryption)
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// Hex HMAC-SHA256 of `msg` under `key`.
pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    // HMAC accepts a key of any length, so `new_from_slice` cannot fail.
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key)
        .unwrap_or_else(|_| unreachable!("HMAC takes any key length"));
    mac.update(msg);
    hex(&mac.finalize().into_bytes())
}

/// Hex SHA-256 of `msg` (hashed IPs, suppressed addresses).
pub fn sha256_hex(msg: &[u8]) -> String {
    hex(&Sha256::digest(msg))
}

/// Constant-time comparison of two hex digests.
pub fn equal_hex(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}
