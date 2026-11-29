use std::any::Any;

use rb_game_room::{DesyncState, JoinRequest, Room, RoomEffect, RoomJoinError, SessionParts};
use rb_sim_netcode::{MatchId, SessionId};

/// What a shard hands back to the side runtime. Everything that frees memory travels here (D1).
pub enum Effect {
    RoomStarted {
        shard: u16,
        match_id: MatchId,
    },
    Room {
        shard: u16,
        match_id: MatchId,
        effect: RoomEffect,
    },
    RoomClosed {
        shard: u16,
        room: Box<Room>,
    },
    RoomFailed {
        shard: u16,
        match_id: MatchId,
        tick: u32,
        room: Box<Room>,
        panic: Box<dyn Any + Send>,
    },
    DropSession(SessionParts),
    /// Agent debug builds: a room's state at a client's desync tick (`Room::desync_state`).
    Desync(Box<DesyncState>),
    JoinFailed {
        match_id: MatchId,
        session: SessionId,
        why: RoomJoinError,
        req: JoinRequest,
    },
    /// The shard thread left its loop (after Drain or Shutdown).
    Stopped {
        shard: u16,
    },
}
