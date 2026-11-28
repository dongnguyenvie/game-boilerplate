//! `TicketVerifier::verify` on any bytes, against two keys (rotation): an error or claims, never a
//! panic. The first bytes pick the clock, so expiry paths are reached too.
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use rb_game_ticket::{TicketSigner, TicketVerifier};

static VERIFIER: LazyLock<TicketVerifier> = LazyLock::new(|| {
    let a = TicketSigner::from_seed(1, &[7; 32]);
    let b = TicketSigner::from_seed(2, &[9; 32]);
    TicketVerifier::new("fuzz", &[(1, a.public_key()), (2, b.public_key())]).unwrap()
});

fuzz_target!(|data: &[u8]| {
    let (now, ticket) = match data.split_first_chunk::<8>() {
        Some((n, rest)) => (u64::from_le_bytes(*n), rest),
        None => (0, data),
    };
    let _ = VERIFIER.verify(ticket, now);
});
