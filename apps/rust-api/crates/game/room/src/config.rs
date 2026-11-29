use rb_sim_netcode::{MatchId, NetMode};
use rb_sim_world::WorldConfig;

/// A game mode (the table lives in `rb_game_app::modes`).
#[derive(Clone, Copy, Debug)]
pub struct ModeSpec {
    pub id: u16,
    pub name: &'static str,
    pub net: NetMode,
    /// `deco_count 0`, `bot_mask 0`, `connected_mask 0` (D11); the seed and the bots are per
    /// match (`RoomConfig`).
    pub world: WorldConfig,
    /// ≤ 8.
    pub slots: u8,
    /// Match length in ticks.
    pub match_ticks: u32,
    /// State sync (C12): bytes per client per tick and view radius.
    pub byte_budget: u32,
    pub view_radius_cells: u16,
    /// A drop-in room (`docs/specs/open-room.md`): no roster, every slot starts as a bot, a
    /// session takes a bot slot over and a slot a human leaves goes back to a bot.
    pub open: bool,
}

/// The reconnect grace of an open room at most: its slot goes back to a bot after it.
const OPEN_GRACE_MS: u32 = 10_000;

/// Per-node room settings (`HostConfig.room_defaults`).
#[derive(Clone, Copy, Debug)]
pub struct RoomDefaults {
    pub input_redundancy: u8,
    pub hash_every: u16,
    pub max_predict: u8,
    pub neutral_after_ms: u32,
    pub reconnect_grace_ms: u32,
    pub empty_close_ms: u32,
    pub kick_after_drop_ms: u32,
    pub arena_bytes: u32,
    /// Agent debug builds only (`docs/debug.md`): states kept at hash ticks for a desync dump; 0
    /// off.
    pub keep_states: u8,
}

impl Default for RoomDefaults {
    fn default() -> Self {
        Self {
            input_redundancy: 2,
            hash_every: 30,
            max_predict: 48,
            neutral_after_ms: 500,
            reconnect_grace_ms: 30_000,
            empty_close_ms: 30_000,
            kick_after_drop_ms: 2_000,
            arena_bytes: 64 * 1024,
            keep_states: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RoomConfig {
    pub match_id: MatchId,
    pub mode: &'static ModeSpec,
    pub seed: u64,
    /// User id per slot; `None` = open (dev directory).
    pub roster: [Option<[u8; 16]>; 8],
    /// Bit i: slot i is a bot in the world of tick 0 (D11), never in `TickInputs::active`.
    /// Always inside the mode's slots and outside the roster (`with_bots`). Never joinable, except
    /// in an open mode, where a session takes the bot's slot over.
    pub bots: u8,
    pub input_redundancy: u8,
    pub hash_every: u16,
    pub max_predict: u8,
    pub neutral_after_ticks: u32,
    pub reconnect_grace_ticks: u32,
    pub empty_close_ticks: u32,
    pub kick_after_drop_ticks: u32,
    pub arena_bytes: u32,
    /// `RoomDefaults::keep_states`; a state-sync room keeps none (its clients have no world).
    pub keep_states: u8,
}

impl RoomConfig {
    pub fn new(
        match_id: MatchId,
        mode: &'static ModeSpec,
        seed: u64,
        roster: [Option<[u8; 16]>; 8],
        d: &RoomDefaults,
    ) -> Self {
        let hz = mode.world.tick_hz.max(1);
        let ticks = |ms: u32| (u64::from(ms) * u64::from(hz)).div_ceil(1000) as u32;
        Self {
            match_id,
            mode,
            seed,
            roster,
            bots: 0,
            input_redundancy: d.input_redundancy,
            hash_every: d.hash_every.max(1),
            max_predict: d.max_predict,
            neutral_after_ticks: ticks(d.neutral_after_ms),
            reconnect_grace_ticks: ticks(if mode.open {
                d.reconnect_grace_ms.min(OPEN_GRACE_MS)
            } else {
                d.reconnect_grace_ms
            }),
            empty_close_ticks: ticks(d.empty_close_ms),
            kick_after_drop_ticks: ticks(d.kick_after_drop_ms),
            // State sync writes a frame of its own per client (256 KiB in the spec).
            arena_bytes: match mode.net {
                NetMode::Relay => d.arena_bytes,
                NetMode::StateSync => d.arena_bytes.saturating_mul(4),
            },
            keep_states: match mode.net {
                NetMode::Relay => d.keep_states,
                NetMode::StateSync => 0,
            },
        }
    }

    /// Sets the bot slots of the match: `mask` minus the slots outside the mode and the roster's
    /// slots (a rostered human always wins its slot).
    pub fn with_bots(mut self, mask: u8) -> Self {
        let slots = match self.mode.slots {
            n if n >= 8 => u8::MAX,
            n => (1u8 << n) - 1,
        };
        let humans = self
            .roster
            .iter()
            .enumerate()
            .fold(0u8, |m, (i, r)| if r.is_some() { m | 1 << i } else { m });
        self.bots = mask & slots & !humans;
        self
    }
}
