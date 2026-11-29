//! World, apply, tick, state_hash, save/load and copy_from: deterministic, and allocation-free
//! after `World::new` (`clone` allocates; use `copy_from` in loops).

// SoA systems index several parallel arrays with one entity index.
#![allow(clippy::needless_range_loop)]

mod arena;
mod checkpoint;
mod config;
mod diff;
mod hash;
mod state;
mod systems;
mod world;

pub use arena::{ARENA_HALF, ArenaMap, PILLAR_COUNT, SPAWN_COUNT, WALL_COUNT};
pub use config::{TUNING, Tuning, WorldConfig, WorldError};
pub use diff::{FieldDiff, StateDiff, state_diff};
pub use hash::StateHasher;
pub use state::{DecoRange, Decos, EventBuf, NO_TARGET, PLAYERS, Players, Projectiles};
pub use world::World;

/// Bump on any change to the gameplay rules or `TUNING`: builds with different rules must never
/// share a match (it is part of the network fingerprint).
pub const RULES_VERSION: u32 = 1;
