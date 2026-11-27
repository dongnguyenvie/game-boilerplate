//! The game mode table (§5.7). The mode worlds have no decorations, no bots and nobody connected
//! (D11); players enter through `Join` system commands. The bots of a match come from its spec
//! (`MatchSpec::bots`, set by matchmaking for `arena8`, `arena8-sync` and `open`) and are spawned in
//! the room's world of tick 0 (`RoomConfig::with_bots`); `duel` matches have none.

use rb_game_room::ModeSpec;
use rb_sim_netcode::NetMode;
use rb_sim_world::WorldConfig;

const fn world(tick_hz: u32) -> WorldConfig {
    WorldConfig {
        seed: 0,
        tick_hz,
        deco_count: 0,
        projectile_cap: 256,
        bot_mask: 0,
        connected_mask: 0,
    }
}

pub static MODES: &[ModeSpec] = &[
    ModeSpec {
        id: 1,
        name: "arena8",
        net: NetMode::Relay,
        world: world(60),
        slots: 8,
        match_ticks: 60 * 60 * 5,
        byte_budget: 0,
        view_radius_cells: 0,
        open: false,
    },
    ModeSpec {
        id: 2,
        name: "duel",
        net: NetMode::Relay,
        world: world(60),
        slots: 2,
        match_ticks: 60 * 60 * 3,
        byte_budget: 0,
        view_radius_cells: 0,
        open: false,
    },
    ModeSpec {
        id: 3,
        name: "arena8-sync",
        net: NetMode::StateSync,
        world: world(30),
        slots: 8,
        match_ticks: 30 * 60 * 5,
        byte_budget: 600,
        view_radius_cells: 24,
        open: false,
    },
    // The drop-in room (docs/specs/open-room.md): 8 bots at tick 0 (the API writes `bots: 0xFF`),
    // a session takes a bot slot over, a slot a human leaves goes back to a bot. 30 min, then the
    // match ends like any other and the clients ask for an open room again.
    ModeSpec {
        id: 4,
        name: "open",
        net: NetMode::Relay,
        world: world(60),
        slots: 8,
        match_ticks: 60 * 60 * 30,
        byte_budget: 0,
        view_radius_cells: 0,
        open: true,
    },
];

pub fn mode(id: u16) -> Option<&'static ModeSpec> {
    MODES.iter().find(|m| m.id == id)
}
