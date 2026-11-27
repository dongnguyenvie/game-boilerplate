//! Refresh tokens and recovery codes.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rb_infra_security::sha256_hex;

/// A refresh token: 32 random bytes, base64url without padding.
pub fn new_refresh_token() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b[..]);
    URL_SAFE_NO_PAD.encode(b)
}

/// The stored hash of a refresh token.
pub fn refresh_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// A recovery code `xxxxx-xxxxx` of 5 random bytes in hex.
pub fn new_recovery_code() -> String {
    let mut b = [0u8; 5];
    rand::fill(&mut b[..]);
    let raw: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}", &raw[..5], &raw[5..])
}

/// The stored hash of a recovery code: dashes and whitespace (space, tab, newline) removed, lower
/// case, SHA-256 hex.
pub fn recovery_hash(code: &str) -> String {
    let norm: String = code
        .chars()
        .filter(|c| !matches!(c, '-' | ' ' | '\t' | '\n'))
        .collect::<String>()
        .to_lowercase();
    sha256_hex(norm.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_go() {
        // sha256 hex of the lower-cased code without dashes and white space
        let want = sha256_hex(b"abcde12345");
        assert_eq!(recovery_hash("abcde-12345"), want);
        assert_eq!(recovery_hash("ABCDE-12345"), want);
        assert_eq!(recovery_hash(" abcde 12345\n"), want);
        assert_eq!(recovery_hash("abcde\t-12345"), want);
        assert_ne!(recovery_hash("abcde-12346"), want);
        assert_eq!(refresh_hash("Tok-en"), sha256_hex(b"Tok-en"));
        let code = new_recovery_code();
        assert_eq!(code.len(), 11);
        assert_eq!(code.as_bytes()[5], b'-');
        assert_eq!(new_refresh_token().len(), 43);
    }
}
