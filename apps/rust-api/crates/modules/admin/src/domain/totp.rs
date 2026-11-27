//! RFC 6238 TOTP with the common authenticator-app settings: SHA-1, 6 digits, 30 s steps, a
//! ±1 step tolerance checked in the order step, step-1, step+1; RFC 4648 base32 secrets of 20
//! random bytes without padding; the otpauth URI with sorted query keys. Hand-written over `hmac`
//! and `sha1` (no TOTP crate, under 40 lines of maths).

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

/// Time step in seconds.
pub const TOTP_PERIOD: i64 = 30;
/// Code length.
pub const TOTP_DIGITS: u32 = 6;
/// Secret size in bytes (160 bits, RFC 4226's recommended length).
pub const TOTP_SECRET_BYTES: usize = 20;

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding.
pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Decodes a secret leniently: trimmed, padded to a multiple of 8, upper-cased, then RFC 4648
/// base32 (not strict). `None` for anything else.
pub fn base32_decode(secret: &str) -> Option<Vec<u8>> {
    let s = secret.trim().to_ascii_uppercase();
    let body = s.trim_end_matches('=');
    // Padding only at the end.
    if body.contains('=') {
        return None;
    }
    // A valid unpadded length leaves 0, 2, 4, 5 or 7 characters in the last group.
    if matches!(body.len() % 8, 1 | 3 | 6) {
        return None;
    }
    let (mut out, mut buf, mut bits) = (Vec::with_capacity(body.len() * 5 / 8), 0u32, 0u32);
    for c in body.bytes() {
        let v = B32.iter().position(|&x| x == c)? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    // Not strict: the leftover bits of the last group are dropped.
    Some(out)
}

/// The code of `key` at time step `step` (RFC 4226 HOTP, dynamic truncation).
pub fn hotp(key: &[u8], step: u64) -> String {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(key)
        .unwrap_or_else(|_| unreachable!("HMAC takes any key length"));
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let o = usize::from(h[h.len() - 1] & 0x0f);
    let bin = (u32::from(h[o] & 0x7f) << 24)
        | (u32::from(h[o + 1]) << 16)
        | (u32::from(h[o + 2]) << 8)
        | u32::from(h[o + 3]);
    format!(
        "{:0width$}",
        bin % 10u32.pow(TOTP_DIGITS),
        width = TOTP_DIGITS as usize
    )
}

/// Constant-time equality of two strings.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Checks `code` against the base32 `secret` at unix second `now` with a ±1 step tolerance and
/// returns the step it matched, which the caller claims once.
pub fn verify_code(secret: &str, code: &str, now: i64) -> Option<i64> {
    let code = code.trim();
    if code.len() != TOTP_DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let key = base32_decode(secret)?;
    let step = now.div_euclid(TOTP_PERIOD);
    [step, step - 1, step + 1].into_iter().find(|&s| {
        u64::try_from(s).is_ok_and(|u| constant_time_eq(hotp(&key, u).as_bytes(), code.as_bytes()))
    })
}

/// Percent-escapes a URI path (path-segment escaping).
fn escape_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-_.~$&+,/:;=@".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-escapes a query value (space as `+`).
fn escape_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The otpauth URI of a new secret (`otpauth://totp/<issuer>:<account>` with
/// the query keys sorted).
pub fn otpauth_uri(issuer: &str, account: &str, secret: &str) -> String {
    format!(
        "otpauth://totp/{}?algorithm=SHA1&digits={TOTP_DIGITS}&issuer={}&period={TOTP_PERIOD}&secret={}",
        escape_path(&format!("{issuer}:{account}")),
        escape_query(issuer),
        escape_query(secret),
    )
}

/// A new base32 secret of [`TOTP_SECRET_BYTES`] random bytes.
pub fn new_totp_secret() -> String {
    let mut b = [0u8; TOTP_SECRET_BYTES];
    rand::fill(&mut b[..]);
    base32_encode(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC_KEY: &[u8] = b"12345678901234567890";

    #[test]
    fn totp_vectors() {
        // RFC 6238 appendix B (SHA-1), the last six of the eight digits
        for (t, code) in [
            (59_i64, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(hotp(RFC_KEY, (t / TOTP_PERIOD) as u64), code, "t={t}");
        }
        let secret = base32_encode(RFC_KEY);
        let now = 1_111_111_111_i64;
        let step = now / TOTP_PERIOD;
        let at = |s: i64| hotp(RFC_KEY, s as u64);
        assert_eq!(verify_code(&secret, &at(step), now), Some(step));
        assert_eq!(verify_code(&secret, &at(step - 1), now), Some(step - 1));
        assert_eq!(verify_code(&secret, &at(step + 1), now), Some(step + 1));
        assert_eq!(verify_code(&secret, &at(step - 2), now), None);
        assert_eq!(verify_code(&secret, &at(step + 2), now), None);
        assert_eq!(verify_code(&secret, "05047a", now), None);
        assert_eq!(verify_code(&secret, "50471", now), None);
        assert_eq!(verify_code(&secret, "0504711", now), None);
        assert_eq!(
            verify_code(&secret, &format!(" {} ", at(step)), now),
            Some(step)
        );
        assert_eq!(verify_code("not base32 !", &at(step), now), None);
    }

    #[test]
    fn base32_rules() {
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32_encode(b"fooba"), "MZXW6YTB");
        assert_eq!(base32_encode(b""), "");
        for n in 0..=24 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base32_decode(&base32_encode(&data)).unwrap(), data, "n={n}");
        }
        assert_eq!(base32_decode("mzxw6ytboi").unwrap(), b"foobar");
        assert_eq!(base32_decode("MZXW6YTBOI======").unwrap(), b"foobar");
        assert_eq!(base32_decode("  MZXW6YTB  ").unwrap(), b"fooba");
        assert_eq!(base32_decode("MZXW1YTB"), None);
        assert_eq!(base32_decode("MZ=XW6YT"), None);
        assert_eq!(new_totp_secret().len(), 32);
        assert!(base32_decode(&new_totp_secret()).is_some_and(|k| k.len() == TOTP_SECRET_BYTES));
    }

    #[test]
    fn otpauth_uri_matches_go() {
        // the path percent-escaped (space as %20, `+` and `@` kept), the query keys sorted, the
        // values query-escaped
        assert_eq!(
            otpauth_uri("Boilerplate Admin", "a+b@x.test", "JBSWY3DPEHPK3PXP"),
            "otpauth://totp/Boilerplate%20Admin:a+b@x.test?algorithm=SHA1&digits=6&issuer=Boilerplate+Admin&period=30&secret=JBSWY3DPEHPK3PXP"
        );
    }
}
