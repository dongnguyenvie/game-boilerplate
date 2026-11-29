//! One match: the authoritative world, the input jitter buffers and the relay or
//! state-sync publish
//! (`docs/specs/server.md` §5.3). Synchronous and clockless: the shard passes `now_us` in.
//! No allocation after `Room::new` in steady state.

mod applied;
mod arena;
mod config;
mod desync;
mod effect;
mod jitter;
mod outbox;
mod player;
mod relay_mode;
mod room;
mod sync_mode;

pub use applied::AppliedRing;
pub use arena::FrameArena;
pub use config::{ModeSpec, RoomConfig, RoomDefaults};
pub use desync::DesyncState;
pub use effect::{MatchResult, RoomEffect};
pub use jitter::{InputBuffer, LeadWindow};
pub use outbox::{Outbox, OutboxError};
pub use player::{JoinRequest, SessionParts};
pub use rb_sim_netcode::{MatchId, SessionId};
pub use room::{PublishReport, Room, RoomJoinError, RoomStatus, StepReport};
