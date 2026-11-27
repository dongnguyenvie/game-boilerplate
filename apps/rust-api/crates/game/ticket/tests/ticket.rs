//! T5 (server.md §10): sign/verify, the expiry boundary, unknown kid, tampered body and
//! signature, wrong server, malformed lengths, key rotation with two kids.
#![cfg(feature = "sign")]
#![allow(clippy::unwrap_used)]

use rb_game_ticket::{JoinClaims, MAX_KEYS, TICKET_MAX, TicketError, TicketSigner, TicketVerifier};

const NOW: u64 = 1_800_000_000_000;

fn claims() -> JoinClaims {
    JoinClaims {
        match_id: [7; 16],
        user_id: [9; 16],
        slot: 3,
        exp_unix_ms: NOW + 30_000,
    }
}

fn signer(kid: u8) -> TicketSigner {
    TicketSigner::from_seed(kid, &[kid.wrapping_add(1); 32])
}

fn verifier(signers: &[&TicketSigner]) -> TicketVerifier {
    let keys: Vec<(u8, [u8; 32])> = signers.iter().map(|s| (s.kid(), s.public_key())).collect();
    TicketVerifier::new("gs-eu-1", &keys).unwrap()
}

#[test]
fn a_signed_ticket_verifies_to_its_claims() {
    let s = signer(1);
    let t = s.sign(&claims(), "gs-eu-1", 42);
    assert!(t.len() <= TICKET_MAX);
    assert_eq!(verifier(&[&s]).verify(&t, NOW), Ok(claims()));
    // Different nonces give different tickets for the same claims.
    assert_ne!(t, s.sign(&claims(), "gs-eu-1", 43));
}

#[test]
fn expiry_is_exclusive() {
    let s = signer(1);
    let v = verifier(&[&s]);
    let t = s.sign(&claims(), "gs-eu-1", 1);
    let exp = claims().exp_unix_ms;
    assert!(v.verify(&t, exp - 1).is_ok());
    assert_eq!(v.verify(&t, exp), Err(TicketError::Expired));
    assert_eq!(v.verify(&t, u64::MAX), Err(TicketError::Expired));
}

#[test]
fn unknown_kid_and_wrong_key_fail() {
    let a = signer(1);
    let b = signer(2);
    let t = b.sign(&claims(), "gs-eu-1", 1);
    assert_eq!(
        verifier(&[&a]).verify(&t, NOW),
        Err(TicketError::UnknownKid)
    );
    // Kid 1 with another key behind it: the signature does not match.
    let forged = TicketSigner::from_seed(1, &[99; 32]).sign(&claims(), "gs-eu-1", 1);
    assert_eq!(
        verifier(&[&a]).verify(&forged, NOW),
        Err(TicketError::BadSignature)
    );
    // Kid 0 is not "empty slot": an unknown kid 0 is still unknown.
    let zero = signer(0).sign(&claims(), "gs-eu-1", 1);
    assert_eq!(
        verifier(&[&a]).verify(&zero, NOW),
        Err(TicketError::UnknownKid)
    );
    assert!(verifier(&[&a, &signer(0)]).verify(&zero, NOW).is_ok());
}

#[test]
fn every_tampered_byte_is_rejected() {
    let s = signer(1);
    let v = verifier(&[&s]);
    let t = s.sign(&claims(), "gs-eu-1", 5);
    for i in 0..t.len() {
        for bit in [0x01u8, 0x80] {
            let mut x = t.clone();
            x[i] ^= bit;
            let r = v.verify(&x, NOW);
            assert!(r.is_err(), "byte {i} bit {bit:#x} accepted");
            if i >= 4 {
                // Body and signature: never decoded as valid claims.
                assert!(
                    matches!(r, Err(TicketError::BadSignature)),
                    "byte {i}: {r:?}"
                );
            }
        }
    }
}

#[test]
fn wrong_server_is_rejected_after_the_signature() {
    let s = signer(1);
    let t = s.sign(&claims(), "gs-us-1", 1);
    assert_eq!(
        verifier(&[&s]).verify(&t, NOW),
        Err(TicketError::WrongServer)
    );
    // A long server id is cut at 32 bytes, on a char boundary.
    let long = "é".repeat(20);
    let t = s.sign(&claims(), &long, 1);
    let cut: String = "é".repeat(16);
    let v = TicketVerifier::new(&cut, &[(1, s.public_key())]).unwrap();
    assert!(v.verify(&t, NOW).is_ok());
}

#[test]
fn malformed_lengths_and_versions() {
    let s = signer(1);
    let v = verifier(&[&s]);
    let t = s.sign(&claims(), "gs-eu-1", 1);
    assert_eq!(v.verify(&[], NOW), Err(TicketError::Malformed));
    assert_eq!(v.verify(&t[..67], NOW), Err(TicketError::Malformed));
    assert_eq!(
        v.verify(&t[..t.len() - 1], NOW),
        Err(TicketError::Malformed)
    );
    let mut longer = t.clone();
    longer.push(0);
    assert_eq!(v.verify(&longer, NOW), Err(TicketError::Malformed));
    assert_eq!(
        v.verify(&vec![1u8; TICKET_MAX + 1], NOW),
        Err(TicketError::Malformed)
    );
    let mut ver = t.clone();
    ver[0] = 2;
    assert_eq!(v.verify(&ver, NOW), Err(TicketError::Malformed));
    let mut len = t.clone();
    len[2] = len[2].wrapping_add(1);
    assert_eq!(v.verify(&len, NOW), Err(TicketError::Malformed));
}

#[test]
fn key_rotation_accepts_both_kids() {
    let old = signer(1);
    let new = signer(2);
    let v = verifier(&[&old, &new]);
    assert!(v.verify(&old.sign(&claims(), "gs-eu-1", 1), NOW).is_ok());
    assert!(v.verify(&new.sign(&claims(), "gs-eu-1", 1), NOW).is_ok());
    // After the old key is retired, its tickets stop working.
    let v = verifier(&[&new]);
    assert_eq!(
        v.verify(&old.sign(&claims(), "gs-eu-1", 1), NOW),
        Err(TicketError::UnknownKid)
    );
}

#[test]
fn verifier_key_limits() {
    let keys: Vec<(u8, [u8; 32])> = (0..=MAX_KEYS as u8)
        .map(|k| (k, signer(k).public_key()))
        .collect();
    assert_eq!(
        TicketVerifier::new("x", &keys).err(),
        Some(TicketError::BadKey)
    );
    assert!(TicketVerifier::new("x", &keys[..MAX_KEYS]).is_ok());
}
