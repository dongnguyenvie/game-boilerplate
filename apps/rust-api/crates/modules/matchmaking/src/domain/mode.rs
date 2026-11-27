//! The matchmaking modes and the game mode each one starts (`rb_game_app::modes`).

use std::time::Duration;

/// One queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    /// The API name (`POST /v1/matchmaking/requests { mode }`).
    pub name: &'static str,
    /// The game mode id the room is built with.
    pub id: u16,
    /// Players in a full match.
    pub size: u8,
    /// The fewest players a match forms with (see [`Mode::fill_wait`]).
    pub min_players: u8,
    /// The slots the matched players leave empty are bots for the whole match (D11).
    pub fill_bots: bool,
    /// A drop-in room (`docs/specs/open-room.md`): no queue, `enqueue` hands out a free slot of
    /// a shared live match at once (`app/join_open.rs`).
    pub open: bool,
    /// Refused in production.
    pub dev_only: bool,
}

pub const MODES: &[Mode] = &[
    Mode {
        name: "arena8",
        id: 1,
        size: 8,
        // Alone after the fill wait: the room fills up with bots. Everyone queued by then shares it.
        min_players: 1,
        fill_bots: true,
        open: false,
        dev_only: false,
    },
    Mode {
        name: "duel-dev",
        id: 2,
        size: 2,
        min_players: 2,
        fill_bots: false,
        open: false,
        dev_only: true,
    },
    Mode {
        name: "arena8-sync",
        id: 3,
        size: 8,
        // Alone after the fill wait: the room fills up with bots. Everyone queued by then shares it.
        min_players: 1,
        fill_bots: true,
        open: false,
        dev_only: false,
    },
    Mode {
        name: "open",
        id: 4,
        size: 8,
        // Never queued: the slots of a match nobody holds are bots, a player takes one over.
        min_players: 1,
        fill_bots: true,
        open: true,
        dev_only: false,
    },
];

/// The mode of `name`, if this environment serves it.
pub fn mode(name: &str, production: bool) -> Option<&'static Mode> {
    MODES
        .iter()
        .find(|m| m.name == name && !(production && m.dev_only))
}

impl Mode {
    /// How long the oldest request waits before a match forms with fewer than `size` players:
    /// `bot_fill` (`MATCHMAKING_FILL_WAIT_MS`) in a mode that fills with bots, so friends who
    /// queue together share the room; zero in a human-only mode.
    pub fn fill_wait(&self, bot_fill: Duration) -> Duration {
        if self.fill_bots {
            bot_fill
        } else {
            Duration::ZERO
        }
    }

    /// The bot slots of a match of `players` humans in slots `0..players` (bit i: slot i).
    pub fn bot_mask(&self, players: usize) -> u8 {
        if !self.fill_bots {
            return 0;
        }
        let all = |n: usize| if n >= 8 { u8::MAX } else { (1u8 << n) - 1 };
        all(usize::from(self.size)) & !all(players)
    }
}
