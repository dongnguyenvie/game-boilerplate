//! The world: construction, command application, the fixed tick pipeline and the read side.

use rb_sim_contract::{Command, Event};
use rb_sim_rng::{Pcg32, stream};

use crate::arena::{ARENA_HALF, ArenaMap};
use crate::config::{TUNING, TickTuning, WorldConfig, WorldError};
use crate::hash::{StateHasher, WordSink};
use crate::state::{Decos, EventBuf, NO_TARGET, PLAYERS, Players, Projectiles};
use crate::systems;

/// Everything a system may touch: each one is `fn run(w: &mut WorldParts)`.
#[derive(Clone, Debug)]
pub(crate) struct WorldParts {
    pub cfg: WorldConfig,
    /// Fixed by `cfg.tick_hz`.
    pub dt: f32,
    /// Completed ticks.
    pub tick: u32,
    pub ticks: TickTuning,
    pub arena: ArenaMap,
    pub players: Players,
    pub projectiles: Projectiles,
    pub decos: Decos,
    pub events: EventBuf,
    pub rng_respawn: Pcg32,
    pub rng_bots: Pcg32,
    pub cmds_rejected: u32,
    pub shots_dropped: u32,
}

impl WorldParts {
    /// The tick count of the snapshot that shows what happens now: events carry it.
    pub(crate) fn event_tick(&self) -> u32 {
        self.tick.wrapping_add(1)
    }
}

#[derive(Clone, Debug)]
pub struct World {
    pub(crate) parts: WorldParts,
}

/// A room moves between threads, so `World` must stay `Send`.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<World>();
};

impl World {
    /// The only call that allocates.
    pub fn new(cfg: WorldConfig) -> Result<World, WorldError> {
        cfg.validate()?;
        let arena = ArenaMap::new(ARENA_HALF);
        let decos = Decos::new(cfg.deco_count, cfg.seed, &arena);
        let mut parts = WorldParts {
            cfg,
            dt: 1.0 / cfg.tick_hz as f32,
            tick: 0,
            ticks: TickTuning::new(&TUNING, cfg.tick_hz),
            players: Players {
                bot_target: [NO_TARGET; PLAYERS],
                ..Players::default()
            },
            projectiles: Projectiles::new(cfg.projectile_cap),
            decos,
            events: EventBuf::new(),
            rng_respawn: Pcg32::new(cfg.seed, stream::RESPAWN),
            rng_bots: Pcg32::new(cfg.seed, stream::BOTS),
            cmds_rejected: 0,
            shots_dropped: 0,
            arena,
        };
        // The players of tick 0 take the spawn point of their index.
        for p in 0..PLAYERS {
            if cfg.connected_mask & (1 << p) != 0 {
                let bot = cfg.bot_mask & (1 << p) != 0;
                let point = parts.arena.spawns()[p];
                systems::input::connect(&mut parts, p, bot, point);
            }
        }
        // Visible as spawned in the snapshot of tick 0 already.
        parts.players.teleport = parts.players.joined;
        parts.players.joined = 0;
        Ok(World { parts })
    }

    /// Validates and latches commands for the next tick. Rejected and counted: an unknown kind, a
    /// player >= 8, `Input` or `Leave` for a player that is not connected, `Join` for one that is.
    /// The last `Input` per player wins.
    pub fn apply(&mut self, cmds: &[Command]) {
        for cmd in cmds {
            systems::input::apply(&mut self.parts, cmd);
        }
    }

    /// One fixed step. No allocation.
    pub fn tick(&mut self) {
        let w = &mut self.parts;
        // Prologue.
        w.events.clear();
        w.players.teleport = w.players.joined;
        w.players.joined = 0;
        w.projectiles.clear_teleport();
        // The order is part of the rules.
        systems::bots::run(w);
        systems::movement::run(w);
        systems::fire::run(w);
        systems::projectiles::run(w);
        systems::hits::run(w);
        systems::respawn::run(w);
        systems::decos::run(w);
        // Epilogue.
        w.tick = w.tick.wrapping_add(1);
    }

    pub fn tick_count(&self) -> u32 {
        self.parts.tick
    }

    /// Seconds per tick.
    pub fn dt(&self) -> f32 {
        self.parts.dt
    }

    pub fn tick_hz(&self) -> u32 {
        self.parts.cfg.tick_hz
    }

    pub fn config(&self) -> &WorldConfig {
        &self.parts.cfg
    }

    /// Hashes the whole simulation state (not this tick's events). Walks every entity, so callers
    /// run it every K ticks.
    pub fn state_hash(&self) -> u64 {
        let mut h = StateHasher::new();
        self.walk(&mut h);
        h.finish()
    }

    /// Every field of the simulation state, as u32 words. This order is the hash order and the
    /// layout of `save_into`; `load` reads it back (checkpoint.rs).
    pub(crate) fn walk(&self, s: &mut impl WordSink) {
        let w = &self.parts;
        s.field("tick");
        s.word(w.tick);
        // The config words: `state_diff` builds the world from them.
        s.field("config");
        s.word(w.cfg.seed as u32);
        s.word((w.cfg.seed >> 32) as u32);
        s.word(w.cfg.tick_hz);
        s.word(w.cfg.deco_count);
        s.word(w.cfg.projectile_cap);
        s.field("rng_respawn");
        s.words(&w.rng_respawn.state());
        s.field("rng_bots");
        s.words(&w.rng_bots.state());
        w.players.walk(s);
        w.projectiles.walk(s);
        w.decos.walk(s);
        s.field("cmds_rejected");
        s.word(w.cmds_rejected);
        s.field("shots_dropped");
        s.word(w.shots_dropped);
    }

    /// Makes this world equal to `other`, for rollback. No allocation.
    ///
    /// # Panics
    ///
    /// When the two worlds were made from different configs.
    pub fn copy_from(&mut self, other: &World) {
        assert!(
            self.parts.cfg == other.parts.cfg,
            "copy_from: the worlds have different configs"
        );
        // Every field is named, so a new one cannot be forgotten.
        let WorldParts {
            cfg: _,
            dt,
            tick,
            ticks,
            arena,
            players,
            projectiles,
            decos,
            events,
            rng_respawn,
            rng_bots,
            cmds_rejected,
            shots_dropped,
        } = &other.parts;
        let w = &mut self.parts;
        w.dt = *dt;
        w.tick = *tick;
        w.ticks = *ticks;
        w.arena.clone_from(arena);
        w.players.clone_from(players);
        w.projectiles.copy_from(projectiles);
        w.decos.copy_from(decos);
        w.events.copy_from(events);
        w.rng_respawn.clone_from(rng_respawn);
        w.rng_bots.clone_from(rng_bots);
        w.cmds_rejected = *cmds_rejected;
        w.shots_dropped = *shots_dropped;
    }

    pub fn players(&self) -> &Players {
        &self.parts.players
    }

    pub fn projectiles(&self) -> &Projectiles {
        &self.parts.projectiles
    }

    pub fn decos(&self) -> &Decos {
        &self.parts.decos
    }

    /// This tick's events.
    pub fn events(&self) -> &[Event] {
        &self.parts.events.items
    }

    pub fn events_dropped(&self) -> u32 {
        self.parts.events.dropped
    }

    /// Agent debug's forced desync (`docs/debug.md`): adds one to `cmds_rejected`, a hashed
    /// counter no rule reads, so the state hash changes and the game does not.
    pub fn debug_nudge(&mut self) {
        let w = &mut self.parts;
        w.cmds_rejected = w.cmds_rejected.wrapping_add(1);
    }

    pub fn cmds_rejected(&self) -> u32 {
        self.parts.cmds_rejected
    }

    /// Walls, spawns and size, for the static channel.
    pub fn arena(&self) -> &ArenaMap {
        &self.parts.arena
    }
}
