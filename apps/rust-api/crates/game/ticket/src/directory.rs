//! Directory values in Redis (§4.8), JSON written by the API and the game node (D9). Ids are
//! strings: uuids in hyphenated form.

use serde::{Deserialize, Serialize};

/// `game:match:<match_id>`, TTL 15 min.
pub const MATCH_KEY_PREFIX: &str = "game:match:";
pub const MATCH_TTL_S: u64 = 15 * 60;
/// `game:srv:<server_id>`, TTL 6 s, heartbeat every 2 s.
pub const SERVER_KEY_PREFIX: &str = "game:srv:";
pub const SERVER_TTL_S: u64 = 6;
pub const HEARTBEAT_S: u64 = 2;
/// Open rooms (`docs/specs/open-room.md`): `game:open:<match_id>` holds an [`OpenRoomDto`],
/// written by the node (TTL [`SERVER_TTL_S`], rewritten every [`HEARTBEAT_S`], deleted at close).
pub const OPEN_KEY_PREFIX: &str = "game:open:";
/// `game:open:<match_id>:slot:<n>`: the API's `incr` claim of a slot whose ticket may still
/// connect (ticket 30 s + 5 s).
pub const OPEN_CLAIM_TTL_S: u64 = 35;
/// `game:open:new:<mode>:<region>`: the API's `incr` right to make a new open room.
pub const OPEN_NEW_TTL_S: u64 = 5;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterSlotDto {
    pub slot: u8,
    pub user_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchSpecDto {
    pub match_id: String,
    /// Game mode id (1 arena8, 2 duel, 3 arena8-sync, 4 open).
    pub mode: u16,
    pub seed: u64,
    pub server_id: String,
    pub roster: Vec<RosterSlotDto>,
    /// Bit i: slot i is a bot for the whole match (D11): the mode's slots the roster leaves
    /// empty, when the mode fills them. Absent (older API) = no bots.
    #[serde(default)]
    pub bots: u8,
    pub created_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerStatusDto {
    pub server_id: String,
    pub region: String,
    pub public_url: String,
    pub proto: u16,
    pub rooms: u32,
    pub capacity: u32,
    pub players: u32,
    pub draining: bool,
    pub updated_unix_ms: u64,
}

/// The node's view of an open room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRoomDto {
    /// Bit i: a human holds slot i (connected, inside the reconnect grace, or joining).
    pub seats: u8,
    /// The match ended: no new player.
    pub ended: bool,
    pub updated_unix_ms: u64,
}

pub fn open_room_key(match_id: &str) -> String {
    format!("{OPEN_KEY_PREFIX}{match_id}")
}

pub fn open_slot_key(match_id: &str, slot: u8) -> String {
    format!("{OPEN_KEY_PREFIX}{match_id}:slot:{slot}")
}

pub fn open_new_key(mode: &str, region: &str) -> String {
    format!("{OPEN_KEY_PREFIX}new:{mode}:{region}")
}

pub fn match_key(match_id: &str) -> String {
    format!("{MATCH_KEY_PREFIX}{match_id}")
}

pub fn server_key(server_id: &str) -> String {
    format!("{SERVER_KEY_PREFIX}{server_id}")
}
