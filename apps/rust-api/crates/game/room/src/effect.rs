use rb_sim_netcode::MatchId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchResult {
    pub match_id: MatchId,
    pub mode: u16,
    pub end_tick: u32,
    pub aborted: bool,
    pub winner: Option<u8>,
    /// Kills per slot.
    pub scores: [u32; 8],
    pub roster: [Option<[u8; 16]>; 8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomEffect {
    Started,
    PlayerConnected(u8),
    PlayerDisconnected(u8),
    MatchEnded(MatchResult),
    Desync {
        slot: u8,
        tick: u32,
    },
    /// Open rooms only: the slots a human holds (connected, inside the reconnect grace, or a
    /// join queued), bit i = slot i. Emitted when the mask changes; the host publishes it so the
    /// API hands out the other slots (docs/specs/open-room.md).
    Seats(u8),
}
