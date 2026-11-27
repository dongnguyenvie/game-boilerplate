//! A throwaway RS256 key pair for outside production: with both JWT keys empty the app makes one
//! at boot (access tokens end at restart; clients refresh).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use rsa::RsaPrivateKey;
use rsa::pkcs1::EncodeRsaPrivateKey;
use rsa::pkcs8::{EncodePublicKey, LineEnding};

/// Base64 of the PEM, the format of `JWT_PRIVATE_KEY` / `JWT_PUBLIC_KEY`.
#[derive(Clone)]
pub struct KeyPair {
    pub private_b64: String,
    pub public_b64: String,
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyPair(..)")
    }
}

/// Makes a 2048-bit pair (slow in debug builds: seconds).
pub fn generate_key_pair() -> Result<KeyPair, String> {
    let mut rng = rsa::rand_core::OsRng;
    let private = RsaPrivateKey::new(&mut rng, 2048).map_err(|e| e.to_string())?;
    let private_pem = private
        .to_pkcs1_pem(LineEnding::LF)
        .map_err(|e| e.to_string())?;
    let public_pem = private
        .to_public_key()
        .to_public_key_pem(LineEnding::LF)
        .map_err(|e| e.to_string())?;
    Ok(KeyPair {
        private_b64: B64.encode(private_pem.as_bytes()),
        public_b64: B64.encode(public_pem.as_bytes()),
    })
}
