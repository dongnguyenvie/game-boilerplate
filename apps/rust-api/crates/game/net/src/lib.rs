//! WebSocket transport and per-connection sessions (`docs/specs/server.md` §5.5). Tokio, no
//! threads, no JSON, no HTTP crates. Talks to rooms only through `Admission` and the queues it
//! hands back.

mod admission;
mod limits;
mod session;
mod transport;
mod ws;

pub use admission::{Admission, Admitted, CloseReason};
pub use limits::{SessionConfig, TokenBucket};
pub use rb_sim_netcode::{MatchId, SessionId};
pub use session::serve;
pub use transport::{ConnRx, ConnTx, Connection, DatagramTx, Listener, NetError};
pub use ws::{WsConfig, WsConn, WsListener};

/// The input ring between a session and its room (§5.5).
pub const INPUT_RING: usize = 64;
/// Room → session frames in flight.
pub const OUTBOX_DEPTH: usize = 4;
