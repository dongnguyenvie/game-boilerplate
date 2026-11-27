//! The sim contract: Command, ids, the #[repr(C)] render layout, version and fingerprint (spec §3).
//!
//! `rb_bin_contract_gen` writes the TypeScript twin from [`registry::REGISTRY`].

// The derives emit `::rb_sim_contract::…` paths, which must resolve inside this crate too.
extern crate self as rb_sim_contract;

pub mod command;
pub mod events;
pub mod frame;
pub mod kinds;
pub mod layout;
pub mod registry;
pub mod statics;

pub use command::{Command, CommandKind, buttons};
pub use events::{Event, EventKind};
pub use frame::{
    FrameHeader, Meta, PlayerStats, Pose, StatsHead, Trailer, header_flags, meta_flags,
    player_flags,
};
pub use kinds::Kind;
pub use layout::{ContractEnum, Layout};
pub use rb_sim_contract_derive::{ContractEnum, Layout};
pub use registry::{
    CONTRACT_FINGERPRINT, REGISTRY, RENDER_CONTRACT_VERSION, SlotLayout, slot_layout,
};
pub use statics::{
    RangeDesc, STATIC_RANGE_CAP, STATIC_SPAWN_CAP, STATIC_WALL_CAP, SpawnPoint, StaticHeader, Wall,
};

pub const MAX_PLAYERS: u32 = 8;
/// A snapshot slot is a multiple of this many bytes.
pub const SLOT_ALIGN: u32 = 64;
/// Default projectile capacity of a world.
pub const PROJECTILE_CAP: u32 = 256;
/// Largest projectile capacity a world accepts.
pub const PROJECTILE_CAP_MAX: u32 = 4096;
/// Largest decoration count a world accepts.
pub const DECO_CAP_MAX: u32 = 65_536;
/// Events one tick can hold; more are counted as dropped.
pub const EVENT_CAP: u32 = 256;
