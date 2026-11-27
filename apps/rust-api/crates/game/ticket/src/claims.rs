use serde::{Deserialize, Serialize};

pub const TICKET_VERSION: u8 = 1;
/// Largest ticket in bytes.
pub const TICKET_MAX: usize = 256;
/// How long a fresh ticket is valid.
pub const TICKET_EXPIRY_MS: u64 = 30_000;
/// Largest `server_id`.
pub const SERVER_ID_MAX: usize = 32;
pub(crate) const DOMAIN: &[u8; 5] = b"rbgt1";
pub(crate) const HEADER: usize = 4;
pub(crate) const SIG_LEN: usize = 64;

/// What a verified ticket says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinClaims {
    pub match_id: [u8; 16],
    pub user_id: [u8; 16],
    pub slot: u8,
    pub exp_unix_ms: u64,
}

/// The signed body (postcard).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketBody<'a> {
    pub match_id: [u8; 16],
    pub user_id: [u8; 16],
    pub slot: u8,
    #[serde(borrow)]
    pub server_id: &'a str,
    pub exp_unix_ms: u64,
    pub nonce: u64,
}

/// The signed message: `b"rbgt1" ‖ version ‖ kid ‖ body_len ‖ body`, into a stack buffer.
pub(crate) fn signed_message<'b>(
    head: &[u8],
    body: &[u8],
    buf: &'b mut [u8; TICKET_MAX],
) -> &'b [u8] {
    let n = DOMAIN.len() + head.len() + body.len();
    buf[..DOMAIN.len()].copy_from_slice(DOMAIN);
    buf[DOMAIN.len()..DOMAIN.len() + head.len()].copy_from_slice(head);
    buf[DOMAIN.len() + head.len()..n].copy_from_slice(body);
    &buf[..n]
}
