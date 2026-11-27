//! The join ticket (`docs/specs/server.md` §4.7): Ed25519-signed claims the API mints and a game
//! node verifies, plus the directory DTOs both sides read from Redis (§4.8, D9). No async, no
//! JSON, no clock: time is passed in.

mod claims;
pub mod directory;
#[cfg(feature = "sign")]
mod sign;
mod verify;

pub use claims::{
    JoinClaims, SERVER_ID_MAX, TICKET_EXPIRY_MS, TICKET_MAX, TICKET_VERSION, TicketBody,
};
#[cfg(feature = "sign")]
pub use sign::TicketSigner;
pub use verify::{MAX_KEYS, TicketError, TicketVerifier};
