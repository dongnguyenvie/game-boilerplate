//! `rb_infra_security`: tokens, password hashing and field encryption.
//!
//! The byte formats are fixed by fixtures (`tests/fixtures/go-security.json`), so a token, hash or
//! ciphertext stored or issued earlier still verifies / decrypts.
//!
//! - [`token`]: [`TokenProvider`] and the RS256 [`JwtProvider`] (fixed claims and lifetimes).
//! - [`hasher`]: [`Hasher`] and [`Argon2idHasher`] (PHC `$argon2id$v=19$m=65536,t=3,p=4$...`).
//! - [`pool`]: [`PasswordHashing`] and [`BoundedHasher`], the async, bounded side of [`Hasher`].
//! - [`crypto`]: [`Cipher`] and [`AesGcmCipher`] (`base64(iv):base64(tag):base64(ciphertext)`),
//!   plus the HMAC / SHA-256 helpers.
//! - [`keys`]: a throwaway RS256 pair for outside production.

pub mod crypto;
pub mod hasher;
pub mod keys;
pub mod pool;
pub mod token;

pub use crypto::{AesGcmCipher, Cipher, CryptoError, equal_hex, hmac_sha256_hex, sha256_hex};
pub use hasher::{Argon2idHasher, Hasher, HasherError, Params};
pub use keys::{KeyPair, generate_key_pair};
pub use pool::{BoundedHasher, Bounds, HashError, PasswordHashing};
pub use token::{
    AUDIENCE_ADMIN, AUDIENCE_MEMBER, Claims, JwtProvider, Token, TokenError, TokenProvider,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use chrono::Duration;
    use serde_json::Value;

    /// Fixtures of the reference token, hash and ciphertext formats
    /// (`tests/fixtures/go-security.json`).
    fn go() -> Value {
        serde_json::from_str(include_str!("../../../../tests/fixtures/go-security.json"))
            .expect("fixture json")
    }

    fn field(v: &Value, k: &str) -> String {
        v[k].as_str().expect(k).to_owned()
    }

    fn b64u(b: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
    }

    fn light() -> Argon2idHasher {
        Argon2idHasher::new(Params {
            memory: 1024,
            time: 1,
            threads: 1,
            ..Params::default()
        })
    }

    /// Writes the Rust-made artifacts for a one-off `go verify` run when `RB_EMIT_DIR` is set.
    fn emit(path: &str, v: &Value) {
        if let Ok(dir) = std::env::var("RB_EMIT_DIR") {
            std::fs::write(
                std::path::Path::new(&dir).join(path),
                serde_json::to_string_pretty(v).unwrap(),
            )
            .unwrap();
        }
    }

    #[test]
    fn jwt_interoperates_with_go() {
        let f = go();
        let p = JwtProvider::new(&field(&f, "privateKeyB64"), &field(&f, "publicKeyB64")).unwrap();
        // fixture token -> parse
        let c = p.parse(&field(&f, "token"), AUDIENCE_MEMBER).unwrap();
        assert_eq!(c.subject, "user-123");
        assert_eq!(c.session_id, "sess-456");
        assert_eq!(c.id, "jti-789");
        assert_eq!(c.audience, AUDIENCE_MEMBER);
        assert!(c.expires_at.unwrap() > chrono::Utc::now());
        let a = p.parse(&field(&f, "adminToken"), AUDIENCE_ADMIN).unwrap();
        assert_eq!(a.subject, "admin-1");
        assert_eq!(a.session_id, "");
        // round trip, and the wire shape (aud array, iss, sid omitted when empty)
        let t = p
            .issue(Claims::new("u1", "s1", AUDIENCE_MEMBER), Duration::hours(1))
            .unwrap();
        let payload: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(t.value.split('.').nth(1).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(payload["iss"], "api");
        assert_eq!(payload["aud"], serde_json::json!(["member"]));
        assert_eq!(payload["sid"], "s1");
        let header: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(t.value.split('.').next().unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(header["alg"], "RS256");
        let back = p.parse(&t.value, AUDIENCE_MEMBER).unwrap();
        assert_eq!(back.subject, "u1");
        let no_sid = p
            .issue(Claims::new("u1", "", AUDIENCE_ADMIN), Duration::hours(1))
            .unwrap();
        let payload: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(no_sid.value.split('.').nth(1).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert!(payload.get("sid").is_none());
        // Artifacts for a one-off external verifier, signed with the fixture key.
        let long = p
            .issue(
                Claims {
                    id: "jti-789".into(),
                    ..Claims::new("user-123", "sess-456", AUDIENCE_MEMBER)
                },
                Duration::days(36500),
            )
            .unwrap();
        emit(
            "rust-token.json",
            &serde_json::json!({
                "token": long.value, "tokenSubject": "user-123", "tokenSession": "sess-456",
                "tokenId": "jti-789"
            }),
        );
    }

    #[test]
    fn jwt_rejects_invalid_tokens() {
        let f = go();
        let p = JwtProvider::new(&field(&f, "privateKeyB64"), &field(&f, "publicKeyB64")).unwrap();
        let tok = field(&f, "token");
        // wrong audience
        assert!(matches!(
            p.parse(&tok, AUDIENCE_ADMIN),
            Err(TokenError::Invalid)
        ));
        // wrong issuer: re-sign with the fixture key but another iss
        let other_key = generate_key_pair().unwrap();
        let other = JwtProvider::new(&other_key.private_b64, &other_key.public_b64).unwrap();
        let foreign = other
            .issue(Claims::new("u", "s", AUDIENCE_MEMBER), Duration::hours(1))
            .unwrap();
        // bad signature (signed by another key)
        assert!(matches!(
            p.parse(&foreign.value, AUDIENCE_MEMBER),
            Err(TokenError::Invalid)
        ));
        // tampered payload
        let parts: Vec<&str> = tok.split('.').collect();
        let forged = format!(
            "{}.{}.{}",
            parts[0],
            b64u(br#"{"iss":"api","sub":"evil","aud":["member"],"exp":99999999999}"#),
            parts[2]
        );
        assert!(matches!(
            p.parse(&forged, AUDIENCE_MEMBER),
            Err(TokenError::Invalid)
        ));
        // alg=none
        let none = format!(
            "{}.{}.",
            b64u(br#"{"alg":"none","typ":"JWT"}"#),
            b64u(br#"{"iss":"api","sub":"evil","aud":["member"],"exp":99999999999}"#)
        );
        assert!(matches!(
            p.parse(&none, AUDIENCE_MEMBER),
            Err(TokenError::Invalid)
        ));
        // garbage
        assert!(matches!(
            p.parse("not.a.token", AUDIENCE_MEMBER),
            Err(TokenError::Invalid)
        ));
        assert!(matches!(
            p.parse("", AUDIENCE_MEMBER),
            Err(TokenError::Invalid)
        ));
        // past exp is Expired
        let expired = p
            .issue(
                Claims::new("u", "s", AUDIENCE_MEMBER),
                Duration::seconds(-60),
            )
            .unwrap();
        assert!(matches!(
            p.parse(&expired.value, AUDIENCE_MEMBER),
            Err(TokenError::Expired)
        ));
    }

    #[test]
    fn jwt_wrong_issuer_is_invalid() {
        // Same key, iss=other: hand-sign through jsonwebtoken.
        let f = go();
        let p = JwtProvider::new(&field(&f, "privateKeyB64"), &field(&f, "publicKeyB64")).unwrap();
        let pem = base64::engine::general_purpose::STANDARD
            .decode(field(&f, "privateKeyB64"))
            .unwrap();
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(&pem).unwrap();
        let claims =
            serde_json::json!({"iss":"other","sub":"u","aud":["member"],"exp":99999999999i64});
        let tok = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
            &claims,
            &key,
        )
        .unwrap();
        assert!(matches!(
            p.parse(&tok, AUDIENCE_MEMBER),
            Err(TokenError::Invalid)
        ));
        // missing exp
        let claims = serde_json::json!({"iss":"api","sub":"u","aud":["member"]});
        let tok = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
            &claims,
            &key,
        )
        .unwrap();
        assert!(matches!(
            p.parse(&tok, AUDIENCE_MEMBER),
            Err(TokenError::Invalid)
        ));
    }

    #[test]
    fn jwt_verify_only() {
        let f = go();
        let p = JwtProvider::new("", &field(&f, "publicKeyB64")).unwrap();
        assert!(p.parse(&field(&f, "token"), AUDIENCE_MEMBER).is_ok());
        assert!(matches!(
            p.issue(Claims::new("u", "s", AUDIENCE_MEMBER), Duration::hours(1)),
            Err(TokenError::NoPrivateKey)
        ));
        assert!(matches!(JwtProvider::new("", ""), Err(TokenError::Key(_))));
        assert!(matches!(
            JwtProvider::new("", "!!!"),
            Err(TokenError::Key(_))
        ));
    }

    #[test]
    fn argon2id_interoperates_with_go() {
        let f = go();
        let h = Argon2idHasher::default();
        let pw = field(&f, "password");
        // fixture hashes verify, default and light costs
        assert!(h.verify(&pw, &field(&f, "hash")).unwrap());
        assert!(h.verify(&pw, &field(&f, "hashLight")).unwrap());
        // round trip, and the PHC shape
        let mine = h.hash(&pw).unwrap();
        assert!(
            mine.starts_with("$argon2id$v=19$m=65536,t=3,p=4$"),
            "{mine}"
        );
        assert_eq!(mine.split('$').count(), 6);
        assert!(h.verify(&pw, &mine).unwrap());
        assert_ne!(mine, h.hash(&pw).unwrap(), "salts differ");
        let l = light().hash(&pw).unwrap();
        assert!(l.starts_with("$argon2id$v=19$m=1024,t=1,p=1$"));
        emit(
            "rust-hash.json",
            &serde_json::json!({ "password": pw, "hash": mine, "hashLight": l }),
        );
    }

    #[test]
    fn argon2id_malformed_and_wrong_password() {
        let f = go();
        let h = light();
        let good = field(&f, "hashLight");
        assert!(!h.verify("wrong", &good).unwrap());
        for bad in [
            "",
            "plain",
            "$argon2i$v=19$m=1024,t=1,p=1$c2FsdHNhbHRzYWx0c2E$aGFzaA",
            "$argon2id$v=18$m=1024,t=1,p=1$c2FsdHNhbHRzYWx0c2E$aGFzaA",
            "$argon2id$v=19$m=x,t=1,p=1$c2FsdHNhbHRzYWx0c2E$aGFzaA",
            "$argon2id$v=19$m=1024,t=1$c2FsdHNhbHRzYWx0c2E$aGFzaA",
            "$argon2id$v=19$m=1024,t=1,p=1$!!!$aGFzaA",
            "$argon2id$v=19$m=1024,t=1,p=1$c2FsdHNhbHRzYWx0c2E",
        ] {
            assert!(
                matches!(h.verify("pw", bad), Err(HasherError::Malformed)),
                "{bad}"
            );
        }
    }

    #[test]
    fn aes_gcm_interoperates_with_go() {
        let f = go();
        let c = AesGcmCipher::new(&field(&f, "encKeyB64")).unwrap();
        let plain = field(&f, "plain");
        assert_eq!(c.decrypt(&field(&f, "cipher")).unwrap(), plain);
        let mine = c.encrypt(&plain).unwrap();
        let parts: Vec<&str> = mine.split(':').collect();
        assert_eq!(parts.len(), 3);
        let b = &base64::engine::general_purpose::STANDARD;
        assert_eq!(b.decode(parts[0]).unwrap().len(), 12);
        assert_eq!(b.decode(parts[1]).unwrap().len(), 16);
        assert_eq!(c.decrypt(&mine).unwrap(), plain);
        assert_ne!(mine, c.encrypt(&plain).unwrap(), "iv differs");
        assert_eq!(c.decrypt(&c.encrypt("").unwrap()).unwrap(), "");
        emit(
            "rust-cipher.json",
            &serde_json::json!({ "plain": plain, "cipher": mine }),
        );
    }

    #[test]
    fn aes_gcm_errors() {
        let f = go();
        let none = AesGcmCipher::new("").unwrap();
        assert!(matches!(none.encrypt("x"), Err(CryptoError::NoKey)));
        assert!(matches!(none.decrypt("a:b:c"), Err(CryptoError::NoKey)));
        assert!(matches!(AesGcmCipher::new("!!!"), Err(CryptoError::Key(_))));
        assert!(matches!(
            AesGcmCipher::new("c2hvcnQ="),
            Err(CryptoError::Key(_))
        ));
        let c = AesGcmCipher::new(&field(&f, "encKeyB64")).unwrap();
        for bad in ["", "a:b", "a:b:c:d", "!!!:!!!:!!!", "AAAA:AAAA:AAAA"] {
            assert!(
                matches!(c.decrypt(bad), Err(CryptoError::Malformed)),
                "{bad}"
            );
        }
        // tampered body and wrong key
        let good = field(&f, "cipher");
        let parts: Vec<&str> = good.split(':').collect();
        let mut body = base64::engine::general_purpose::STANDARD
            .decode(parts[2])
            .unwrap();
        body[0] ^= 1;
        let tampered = format!(
            "{}:{}:{}",
            parts[0],
            parts[1],
            base64::engine::general_purpose::STANDARD.encode(body)
        );
        assert!(matches!(c.decrypt(&tampered), Err(CryptoError::Decryption)));
        let other = AesGcmCipher::new(&base64::engine::general_purpose::STANDARD.encode([9u8; 32]))
            .unwrap();
        assert!(matches!(other.decrypt(&good), Err(CryptoError::Decryption)));
    }

    #[test]
    fn digests_match_go() {
        let f = go();
        let (k, m) = (field(&f, "hmacKey"), field(&f, "hmacMsg"));
        assert_eq!(
            hmac_sha256_hex(k.as_bytes(), m.as_bytes()),
            field(&f, "hmac")
        );
        assert_eq!(sha256_hex(m.as_bytes()), field(&f, "sha"));
        assert!(equal_hex(&field(&f, "sha"), &sha256_hex(m.as_bytes())));
        assert!(!equal_hex("ab", "abc"));
        assert!(!equal_hex("ab", "ac"));
    }
}
