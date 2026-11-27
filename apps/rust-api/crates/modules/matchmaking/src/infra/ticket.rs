//! The ticket key: `rb_game_ticket::TicketSigner`, base64url.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rb_game_ticket::{JoinClaims, TicketSigner};
use uuid::Uuid;

use crate::app::TicketMinter;

pub struct Ed25519TicketMinter(TicketSigner);

impl Ed25519TicketMinter {
    /// From the base64 32-byte seed of `MATCHMAKING_TICKET_KEY`.
    pub fn from_base64_seed(kid: u8, seed_b64: &str) -> Result<Self, String> {
        let raw = STANDARD
            .decode(seed_b64.trim())
            .map_err(|e| format!("MATCHMAKING_TICKET_KEY: {e}"))?;
        let seed: [u8; 32] = raw
            .try_into()
            .map_err(|_| "MATCHMAKING_TICKET_KEY: expected 32 bytes".to_owned())?;
        Ok(Self::from_seed(kid, &seed))
    }

    pub fn from_seed(kid: u8, seed: &[u8; 32]) -> Self {
        Self(TicketSigner::from_seed(kid, seed))
    }

    /// The public key, for `GAME_TICKET_KEYS`.
    pub fn public_key_base64(&self) -> String {
        STANDARD.encode(self.0.public_key())
    }
}

impl TicketMinter for Ed25519TicketMinter {
    fn mint(
        &self,
        match_id: Uuid,
        user: Uuid,
        slot: u8,
        server_id: &str,
        exp_unix_ms: u64,
    ) -> String {
        let claims = JoinClaims {
            match_id: *match_id.as_bytes(),
            user_id: *user.as_bytes(),
            slot,
            exp_unix_ms,
        };
        URL_SAFE_NO_PAD.encode(self.0.sign(&claims, server_id, rand::random()))
    }
}
