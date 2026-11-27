//! Everything TypeScript needs, as data, plus the contract fingerprint and the slot layout.
//!
//! The order of `STRUCTS`, `ENUMS` and `CONSTS` is part of the fingerprint: append at the end.

use crate::layout::{
    ConstDesc, ContractEnum, FieldDesc, Layout, VariantDesc, combine, consts_fingerprint,
};
use crate::{
    Command, CommandKind, DECO_CAP_MAX, EVENT_CAP, Event, EventKind, FrameHeader, Kind,
    MAX_PLAYERS, Meta, PROJECTILE_CAP, PROJECTILE_CAP_MAX, PlayerStats, Pose, RangeDesc,
    SLOT_ALIGN, STATIC_RANGE_CAP, STATIC_SPAWN_CAP, STATIC_WALL_CAP, SpawnPoint, StaticHeader,
    StatsHead, Trailer, Wall, buttons, header_flags, meta_flags, player_flags,
};

/// Bump when the layout changes, then `pnpm generate:contract`.
pub const RENDER_CONTRACT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug)]
pub struct StructDesc {
    pub name: &'static str,
    pub size: u32,
    pub fields: &'static [FieldDesc],
    pub fingerprint: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct EnumDesc {
    pub name: &'static str,
    pub variants: &'static [VariantDesc],
    pub fingerprint: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Registry {
    pub version: u32,
    pub structs: &'static [StructDesc],
    pub enums: &'static [EnumDesc],
    pub consts: &'static [ConstDesc],
    pub fingerprint: u64,
}

pub const fn struct_desc<T: Layout>() -> StructDesc {
    StructDesc {
        name: T::NAME,
        size: T::SIZE,
        fields: T::FIELDS,
        fingerprint: T::FINGERPRINT,
    }
}

pub const fn enum_desc<T: ContractEnum>() -> EnumDesc {
    EnumDesc {
        name: T::NAME,
        variants: T::VARIANTS,
        fingerprint: T::FINGERPRINT,
    }
}

const STRUCTS: &[StructDesc] = &[
    struct_desc::<FrameHeader>(),
    struct_desc::<Pose>(),
    struct_desc::<Meta>(),
    struct_desc::<StatsHead>(),
    struct_desc::<PlayerStats>(),
    struct_desc::<Trailer>(),
    struct_desc::<Event>(),
    struct_desc::<Command>(),
    struct_desc::<StaticHeader>(),
    struct_desc::<Wall>(),
    struct_desc::<SpawnPoint>(),
    struct_desc::<RangeDesc>(),
];

const ENUMS: &[EnumDesc] = &[
    enum_desc::<Kind>(),
    enum_desc::<EventKind>(),
    enum_desc::<CommandKind>(),
];

const fn constant(name: &'static str, value: u32) -> ConstDesc {
    ConstDesc { name, value }
}

/// Every constant TypeScript needs.
pub const CONSTS: &[ConstDesc] = &[
    constant("META_VISIBLE", meta_flags::VISIBLE),
    constant("META_TELEPORT", meta_flags::TELEPORT),
    constant("META_GEN_SHIFT", meta_flags::GEN_SHIFT),
    constant("META_GEN_MASK", meta_flags::GEN_MASK),
    constant("HEADER_RESYNC", header_flags::RESYNC),
    constant("HEADER_PAUSED", header_flags::PAUSED),
    constant("PLAYER_CONNECTED", player_flags::CONNECTED),
    constant("PLAYER_BOT", player_flags::BOT),
    constant("PLAYER_ALIVE", player_flags::ALIVE),
    constant("PLAYER_INVULN", player_flags::INVULN),
    constant("BUTTON_FIRE", buttons::FIRE),
    constant("MAX_PLAYERS", MAX_PLAYERS),
    constant("SLOT_ALIGN", SLOT_ALIGN),
    constant("PROJECTILE_CAP", PROJECTILE_CAP),
    constant("PROJECTILE_CAP_MAX", PROJECTILE_CAP_MAX),
    constant("DECO_CAP_MAX", DECO_CAP_MAX),
    constant("EVENT_CAP", EVENT_CAP),
    constant("STATIC_WALL_CAP", STATIC_WALL_CAP),
    constant("STATIC_SPAWN_CAP", STATIC_SPAWN_CAP),
    constant("STATIC_RANGE_CAP", STATIC_RANGE_CAP),
];

/// version, every struct fingerprint, every enum fingerprint, the consts fingerprint.
pub const CONTRACT_FINGERPRINT: u64 = {
    let mut parts = [0u64; 1 + STRUCTS.len() + ENUMS.len() + 1];
    parts[0] = RENDER_CONTRACT_VERSION as u64;
    let mut at = 1;
    let mut i = 0;
    while i < STRUCTS.len() {
        parts[at] = STRUCTS[i].fingerprint;
        at += 1;
        i += 1;
    }
    i = 0;
    while i < ENUMS.len() {
        parts[at] = ENUMS[i].fingerprint;
        at += 1;
        i += 1;
    }
    parts[at] = consts_fingerprint(CONSTS);
    combine(&parts)
};

pub const REGISTRY: Registry = Registry {
    version: RENDER_CONTRACT_VERSION,
    structs: STRUCTS,
    enums: ENUMS,
    consts: CONSTS,
    fingerprint: CONTRACT_FINGERPRINT,
};

/// The fingerprint in u32 halves, so TypeScript compares it without BigInt.
pub const fn fingerprint_lo() -> u32 {
    CONTRACT_FINGERPRINT as u32
}

pub const fn fingerprint_hi() -> u32 {
    (CONTRACT_FINGERPRINT >> 32) as u32
}

/// Byte offsets of a snapshot slot of one capacity. This is the only place they are computed:
/// TypeScript reads them from the frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotLayout {
    pub instance_cap: u32,
    pub pose_offset: u32,
    pub meta_offset: u32,
    pub stats_offset: u32,
    pub trailer_offset: u32,
    pub slot_bytes: u32,
}

/// `instance_cap` is at most `MAX_PLAYERS + PROJECTILE_CAP_MAX + DECO_CAP_MAX`, far below any
/// u32 overflow.
pub const fn slot_layout(instance_cap: u32) -> SlotLayout {
    let pose_offset = FrameHeader::SIZE;
    let meta_offset = pose_offset + instance_cap * Pose::SIZE;
    let stats_offset = meta_offset + instance_cap * Meta::SIZE;
    let stats_end = stats_offset + StatsHead::SIZE + MAX_PLAYERS * PlayerStats::SIZE;
    let slot_bytes = (stats_end + Trailer::SIZE).next_multiple_of(SLOT_ALIGN);
    SlotLayout {
        instance_cap,
        pose_offset,
        meta_offset,
        stats_offset,
        trailer_offset: slot_bytes - Trailer::SIZE,
        slot_bytes,
    }
}
