//! The 8 player slots, as parallel arrays.

use rb_sim_contract::{Command, MAX_PLAYERS, player_flags};

use crate::hash::WordSink;

/// `MAX_PLAYERS` as an array length.
pub const PLAYERS: usize = MAX_PLAYERS as usize;
/// `Players::bot_target` when a bot has no target.
pub const NO_TARGET: u8 = 0xFF;

#[derive(Clone, Debug, Default)]
pub struct Players {
    pub x: [f32; PLAYERS],
    pub y: [f32; PLAYERS],
    pub vx: [f32; PLAYERS],
    pub vy: [f32; PLAYERS],
    /// Radians, from the latched command.
    pub aim: [f32; PLAYERS],
    pub hp: [u32; PLAYERS],
    /// `player_flags`.
    pub flags: [u32; PLAYERS],
    /// Ticks until the next shot.
    pub cooldown: [u32; PLAYERS],
    /// Ticks until respawn (dead only).
    pub respawn: [u32; PLAYERS],
    /// Ticks of invulnerability left.
    pub invuln: [u32; PLAYERS],
    pub kills: [u32; PLAYERS],
    pub deaths: [u32; PLAYERS],
    /// Bumped on every spawn, together with the teleport bit.
    pub generation: [u16; PLAYERS],
    /// Bitmask: the player spawned in this tick.
    pub teleport: u8,
    /// Spawned by `apply`: the next tick moves these into `teleport`.
    pub(crate) joined: u8,
    /// Latched: stays until a newer Input command.
    pub input: [Command; PLAYERS],
    /// Ticks until a bot picks a new wander point.
    pub bot_timer: [u32; PLAYERS],
    pub bot_target: [u8; PLAYERS],
    pub bot_wx: [f32; PLAYERS],
    pub bot_wy: [f32; PLAYERS],
}

impl Players {
    /// Whether every bit of `mask` is set in the flags of player `p`.
    #[inline]
    pub fn has(&self, p: usize, mask: u32) -> bool {
        self.flags[p] & mask == mask
    }

    #[inline]
    pub fn is_connected(&self, p: usize) -> bool {
        self.has(p, player_flags::CONNECTED)
    }

    #[inline]
    pub fn is_alive(&self, p: usize) -> bool {
        self.has(p, player_flags::ALIVE)
    }

    pub(crate) fn walk(&self, h: &mut impl WordSink) {
        h.field("players.x");
        h.floats(&self.x);
        h.field("players.y");
        h.floats(&self.y);
        h.field("players.vx");
        h.floats(&self.vx);
        h.field("players.vy");
        h.floats(&self.vy);
        h.field("players.aim");
        h.floats(&self.aim);
        h.field("players.hp");
        h.words(&self.hp);
        h.field("players.flags");
        h.words(&self.flags);
        h.field("players.cooldown");
        h.words(&self.cooldown);
        h.field("players.respawn");
        h.words(&self.respawn);
        h.field("players.invuln");
        h.words(&self.invuln);
        h.field("players.kills");
        h.words(&self.kills);
        h.field("players.deaths");
        h.words(&self.deaths);
        h.field("players.generation");
        h.halves(&self.generation);
        h.field("players.teleport");
        h.word(u32::from(self.teleport));
        h.field("players.joined");
        h.word(u32::from(self.joined));
        // 4 words per player: head, buttons, move_xy, aim.
        h.field("players.input");
        for c in &self.input {
            h.words(&[c.head, c.buttons, c.move_xy, c.aim]);
        }
        h.field("players.bot_timer");
        h.words(&self.bot_timer);
        h.field("players.bot_target");
        h.bytes(&self.bot_target);
        h.field("players.bot_wx");
        h.floats(&self.bot_wx);
        h.field("players.bot_wy");
        h.floats(&self.bot_wy);
    }
}
