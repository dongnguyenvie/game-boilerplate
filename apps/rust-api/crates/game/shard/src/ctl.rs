use rb_game_room::{JoinRequest, Room};
use rb_sim_netcode::{MatchId, SessionId};

pub enum ShardCtl {
    Adopt(Box<Room>),
    Join {
        match_id: MatchId,
        req: JoinRequest,
    },
    Leave {
        match_id: MatchId,
        slot: u8,
        session: SessionId,
    },
    /// Stop accepting `Adopt`; rooms run to the end, then the thread exits.
    Drain,
    /// Rooms get `MatchEnded{aborted}`, then the thread exits.
    Shutdown,
}
