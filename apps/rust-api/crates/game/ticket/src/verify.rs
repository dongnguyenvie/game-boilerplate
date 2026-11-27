use ed25519_dalek::{Signature, VerifyingKey};

use crate::claims::{
    HEADER, JoinClaims, SIG_LEN, TICKET_MAX, TICKET_VERSION, TicketBody, signed_message,
};

/// Trusted keys per node (rotation).
pub const MAX_KEYS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TicketError {
    #[error("malformed ticket")]
    Malformed,
    #[error("unknown key id")]
    UnknownKid,
    #[error("bad signature")]
    BadSignature,
    #[error("ticket expired")]
    Expired,
    #[error("ticket for another server")]
    WrongServer,
    #[error("bad public key")]
    BadKey,
}

pub struct TicketVerifier {
    server_id: String,
    keys: [(u8, Option<VerifyingKey>); MAX_KEYS],
}

impl TicketVerifier {
    /// `keys`: (kid, Ed25519 public key), at most 8.
    pub fn new(server_id: &str, keys: &[(u8, [u8; 32])]) -> Result<Self, TicketError> {
        if keys.len() > MAX_KEYS {
            return Err(TicketError::BadKey);
        }
        let mut set = [(0u8, None); MAX_KEYS];
        for (slot, (kid, key)) in set.iter_mut().zip(keys) {
            let vk = VerifyingKey::from_bytes(key).map_err(|_| TicketError::BadKey)?;
            *slot = (*kid, Some(vk));
        }
        Ok(Self {
            server_id: server_id.to_owned(),
            keys: set,
        })
    }

    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    /// Order: length/version → kid → signature (`verify_strict`) → body → server id → expiry.
    pub fn verify(&self, ticket: &[u8], now_unix_ms: u64) -> Result<JoinClaims, TicketError> {
        if ticket.len() < HEADER + SIG_LEN
            || ticket.len() > TICKET_MAX
            || ticket[0] != TICKET_VERSION
        {
            return Err(TicketError::Malformed);
        }
        let kid = ticket[1];
        let body_len = usize::from(u16::from_le_bytes([ticket[2], ticket[3]]));
        if HEADER + body_len + SIG_LEN != ticket.len() {
            return Err(TicketError::Malformed);
        }
        let key = self
            .keys
            .iter()
            .find_map(|(k, v)| if *k == kid { v.as_ref() } else { None })
            .ok_or(TicketError::UnknownKid)?;
        let body = &ticket[HEADER..HEADER + body_len];
        let mut sig = [0u8; SIG_LEN];
        sig.copy_from_slice(&ticket[HEADER + body_len..]);
        let mut buf = [0u8; TICKET_MAX];
        let msg = signed_message(&ticket[..HEADER], body, &mut buf);
        key.verify_strict(msg, &Signature::from_bytes(&sig))
            .map_err(|_| TicketError::BadSignature)?;
        let b: TicketBody<'_> = postcard::from_bytes(body).map_err(|_| TicketError::Malformed)?;
        if b.server_id != self.server_id {
            return Err(TicketError::WrongServer);
        }
        if now_unix_ms >= b.exp_unix_ms {
            return Err(TicketError::Expired);
        }
        Ok(JoinClaims {
            match_id: b.match_id,
            user_id: b.user_id,
            slot: b.slot,
            exp_unix_ms: b.exp_unix_ms,
        })
    }
}
