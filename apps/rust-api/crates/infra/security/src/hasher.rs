//! Password / one-time-code hashing: Argon2id in the standard PHC string format.
//!
//! Compatibility: `$argon2id$v=19$m=65536,t=3,p=4$<salt>$<hash>` with unpadded standard base64,
//! 16-byte salt, 32-byte key. `verify` reads the parameters and the key length from the stored
//! hash, so a hash made with other costs also verifies.

use argon2::{Algorithm, Argon2, Params as Argon2Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;

/// Why hashing or verifying failed.
#[derive(Debug, thiserror::Error)]
pub enum HasherError {
    /// Not an Argon2id v19 PHC string.
    #[error("argon2id: malformed hash")]
    Malformed,
    /// Costs refused by the algorithm, or the system has no randomness.
    #[error("argon2id: {0}")]
    Hash(String),
}

/// Cost parameters of new hashes.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    /// KiB.
    pub memory: u32,
    pub time: u32,
    pub threads: u32,
    pub salt_len: usize,
    pub key_len: usize,
}

impl Default for Params {
    /// The default costs: m = 64 MiB, t = 3, p = 4.
    fn default() -> Self {
        Self {
            memory: 64 * 1024,
            time: 3,
            threads: 4,
            salt_len: 16,
            key_len: 32,
        }
    }
}

/// Hashes and verifies passwords. CPU- and memory-heavy: async code goes through
/// [`crate::PasswordHashing`] ([`crate::BoundedHasher`]), never `spawn_blocking` on its own.
pub trait Hasher: Send + Sync {
    fn hash(&self, password: &str) -> Result<String, HasherError>;
    /// `Ok(false)` for a wrong password, `Err(Malformed)` for a stored value that is no hash.
    fn verify(&self, password: &str, encoded: &str) -> Result<bool, HasherError>;
}

/// The Argon2id [`Hasher`].
#[derive(Debug, Clone, Default)]
pub struct Argon2idHasher {
    params: Params,
}

impl Argon2idHasher {
    pub fn new(params: Params) -> Self {
        Self { params }
    }
}

fn derive(
    password: &[u8],
    salt: &[u8],
    memory: u32,
    time: u32,
    threads: u32,
    out_len: usize,
) -> Result<Vec<u8>, HasherError> {
    let params = Argon2Params::new(memory, time, threads, Some(out_len))
        .map_err(|e| HasherError::Hash(e.to_string()))?;
    let mut out = vec![0u8; out_len];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password, salt, &mut out)
        .map_err(|e| HasherError::Hash(e.to_string()))?;
    Ok(out)
}

/// `m=..,t=..,p=..` to its three numbers.
fn costs(s: &str) -> Option<(u32, u32, u32)> {
    let mut it = s.split(',');
    let m = it.next()?.strip_prefix("m=")?.parse().ok()?;
    let t = it.next()?.strip_prefix("t=")?.parse().ok()?;
    let p = it.next()?.strip_prefix("p=")?.parse().ok()?;
    it.next().is_none().then_some((m, t, p))
}

impl Hasher for Argon2idHasher {
    fn hash(&self, password: &str) -> Result<String, HasherError> {
        let p = self.params;
        let mut salt = vec![0u8; p.salt_len];
        rand::fill(&mut salt[..]);
        let key = derive(
            password.as_bytes(),
            &salt,
            p.memory,
            p.time,
            p.threads,
            p.key_len,
        )?;
        Ok(format!(
            "$argon2id$v=19$m={},t={},p={}${}${}",
            p.memory,
            p.time,
            p.threads,
            B64.encode(&salt),
            B64.encode(&key)
        ))
    }

    fn verify(&self, password: &str, encoded: &str) -> Result<bool, HasherError> {
        let parts: Vec<&str> = encoded.split('$').collect();
        if parts.len() != 6 || !parts[0].is_empty() || parts[1] != "argon2id" || parts[2] != "v=19"
        {
            return Err(HasherError::Malformed);
        }
        let (m, t, p) = costs(parts[3]).ok_or(HasherError::Malformed)?;
        let salt = B64.decode(parts[4]).map_err(|_| HasherError::Malformed)?;
        let want = B64.decode(parts[5]).map_err(|_| HasherError::Malformed)?;
        let got = derive(password.as_bytes(), &salt, m, t, p, want.len())
            .map_err(|_| HasherError::Malformed)?;
        Ok(constant_time_eq(&got, &want))
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
