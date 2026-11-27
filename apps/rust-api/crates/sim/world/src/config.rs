//! World configuration and the rule constants.

use core::fmt;

use rb_sim_contract::{DECO_CAP_MAX, PROJECTILE_CAP, PROJECTILE_CAP_MAX};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldConfig {
    pub seed: u64,
    /// 30 or 60.
    pub tick_hz: u32,
    /// At most `DECO_CAP_MAX`.
    pub deco_count: u32,
    /// 1..=`PROJECTILE_CAP_MAX`.
    pub projectile_cap: u32,
    /// Bit i: player i is a bot.
    pub bot_mask: u8,
    /// Bit i: player i is present at tick 0.
    pub connected_mask: u8,
}

impl Default for WorldConfig {
    /// The local demo: one human (player 0), seven bots, 50k decorations.
    fn default() -> Self {
        Self {
            seed: 1,
            tick_hz: 60,
            deco_count: 50_000,
            projectile_cap: PROJECTILE_CAP,
            bot_mask: 0b1111_1110,
            connected_mask: 0xFF,
        }
    }
}

impl WorldConfig {
    pub(crate) fn validate(&self) -> Result<(), WorldError> {
        if self.tick_hz != 30 && self.tick_hz != 60 {
            return Err(WorldError::TickHz(self.tick_hz));
        }
        if self.deco_count > DECO_CAP_MAX {
            return Err(WorldError::DecoCount(self.deco_count));
        }
        if self.projectile_cap == 0 || self.projectile_cap > PROJECTILE_CAP_MAX {
            return Err(WorldError::ProjectileCap(self.projectile_cap));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldError {
    TickHz(u32),
    DecoCount(u32),
    ProjectileCap(u32),
    /// `load`: the bytes are not the length of a saved state.
    StateSize,
    /// `load`: saved by a world with another seed, tick rate or capacity.
    StateConfig,
    /// `load`: a value no world can hold.
    StateValue,
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TickHz(v) => write!(f, "tick_hz must be 30 or 60, got {v}"),
            Self::DecoCount(v) => write!(f, "deco_count must be at most {DECO_CAP_MAX}, got {v}"),
            Self::ProjectileCap(v) => {
                write!(
                    f,
                    "projectile_cap must be 1..={PROJECTILE_CAP_MAX}, got {v}"
                )
            }
            Self::StateSize => f.write_str("saved state has the wrong length"),
            Self::StateConfig => f.write_str("saved state is from a world with another config"),
            Self::StateValue => f.write_str("saved state holds an impossible value"),
        }
    }
}

impl core::error::Error for WorldError {}

/// Rule constants. Durations in seconds become ticks once, in `World::new`.
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    pub player_radius: f32,
    /// Units per second, like every speed here.
    pub player_speed: f32,
    pub hp_max: u32,
    pub fire_interval_s: f32,
    pub projectile_speed: f32,
    pub projectile_radius: f32,
    pub projectile_life_s: f32,
    pub damage: u32,
    pub respawn_s: f32,
    pub invuln_s: f32,
    pub bot_retarget_s: f32,
    pub bot_wander_s: (f32, f32),
    pub bot_fire_range: f32,
    /// Radians, applied as ± around the exact aim.
    pub bot_aim_error: f32,
}

pub const TUNING: Tuning = Tuning {
    player_radius: 0.5,
    player_speed: 6.0,
    hp_max: 100,
    fire_interval_s: 0.125,
    projectile_speed: 20.0,
    projectile_radius: 0.15,
    projectile_life_s: 1.0,
    damage: 25,
    respawn_s: 2.0,
    invuln_s: 1.0,
    bot_retarget_s: 0.5,
    bot_wander_s: (1.0, 2.0),
    bot_fire_range: 15.0,
    bot_aim_error: 0.15,
};

/// The [`Tuning`] durations in ticks of one world.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TickTuning {
    pub fire_interval: u32,
    pub projectile_life: u32,
    pub respawn: u32,
    pub invuln: u32,
    pub bot_retarget: u32,
    pub bot_wander_min: u32,
    pub bot_wander_max: u32,
}

impl TickTuning {
    pub(crate) fn new(t: &Tuning, tick_hz: u32) -> Self {
        // Round half up, at least one tick.
        let ticks = |s: f32| ((s * tick_hz as f32 + 0.5).floor() as u32).max(1);
        Self {
            fire_interval: ticks(t.fire_interval_s),
            projectile_life: ticks(t.projectile_life_s),
            respawn: ticks(t.respawn_s),
            invuln: ticks(t.invuln_s),
            bot_retarget: ticks(t.bot_retarget_s),
            bot_wander_min: ticks(t.bot_wander_s.0),
            bot_wander_max: ticks(t.bot_wander_s.1),
        }
    }
}
