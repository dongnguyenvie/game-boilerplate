//! T2: the byte layout of every contract struct, the fingerprint, the slot layout and `Command`.

use rb_sim_contract::registry::{self, struct_desc};
use rb_sim_contract::*;

/// `(name, [(field, byte offset)])`. A change here is a contract change: bump the version.
const EXPECTED: &[(&str, &[&str])] = &[
    (
        "FrameHeader",
        &[
            "seq_begin",
            "contract_version",
            "fingerprint_lo",
            "fingerprint_hi",
            "tick",
            "sim_time",
            "tick_hz",
            "instance_cap",
            "visible_count",
            "pose_offset",
            "meta_offset",
            "stats_offset",
            "static_version",
            "flags",
            "slot_bytes",
            "reserved",
        ],
    ),
    ("Pose", &["x", "y", "z", "rot"]),
    ("Meta", &["kind", "anim", "tint", "flags"]),
    (
        "StatsHead",
        &[
            "entity_total",
            "projectile_count",
            "cmds_rejected",
            "events_dropped",
        ],
    ),
    (
        "PlayerStats",
        &[
            "hp",
            "kills",
            "deaths",
            "respawn_ticks",
            "flags",
            "reserved0",
            "reserved1",
            "reserved2",
        ],
    ),
    ("Trailer", &["seq_end"]),
    ("Event", &["kind", "tick", "x", "y", "a", "b"]),
    ("Command", &["head", "buttons", "move_xy", "aim"]),
    (
        "StaticHeader",
        &[
            "version",
            "arena_half",
            "wall_count",
            "spawn_count",
            "range_count",
            "wall_offset",
            "spawn_offset",
            "range_offset",
        ],
    ),
    ("Wall", &["min_x", "min_y", "max_x", "max_y"]),
    ("SpawnPoint", &["x", "y", "rot", "reserved"]),
    ("RangeDesc", &["kind", "start", "count", "reserved"]),
];

#[test]
fn every_struct_has_the_expected_offsets_and_size() {
    assert_eq!(REGISTRY.structs.len(), EXPECTED.len());
    for (s, (name, fields)) in REGISTRY.structs.iter().zip(EXPECTED) {
        assert_eq!(s.name, *name);
        assert_eq!(s.size as usize, fields.len() * 4, "{name} size");
        let got: Vec<(&str, u32)> = s.fields.iter().map(|f| (f.name, f.offset)).collect();
        let want: Vec<(&str, u32)> = fields
            .iter()
            .copied()
            .zip((0u32..).map(|i| i * 4))
            .collect();
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn the_descriptors_match_rustc_sizes() {
    assert_eq!(
        struct_desc::<FrameHeader>().size as usize,
        size_of::<FrameHeader>()
    );
    assert_eq!(size_of::<Command>(), 16);
    assert_eq!(size_of::<Event>(), 24);
}

#[test]
fn the_committed_fingerprint_matches_this_build() {
    let file = include_str!("../contract.fingerprint");
    let want =
        format!("version {RENDER_CONTRACT_VERSION}\nfingerprint 0x{CONTRACT_FINGERPRINT:016x}\n");
    assert!(file.ends_with(&want), "file:\n{file}\nbuild:\n{want}");
    assert_eq!(
        u64::from(registry::fingerprint_lo()) | (u64::from(registry::fingerprint_hi()) << 32),
        CONTRACT_FINGERPRINT
    );
}

#[test]
fn enums_round_trip_and_reject_unknown_values() {
    for v in 0..32 {
        assert_eq!(
            Kind::from_u32(v).map(ContractEnum::to_u32),
            (v <= 5).then_some(v)
        );
        assert_eq!(
            EventKind::from_u32(v).map(ContractEnum::to_u32),
            (1..=4).contains(&v).then_some(v)
        );
        assert_eq!(
            CommandKind::from_u32(v).map(ContractEnum::to_u32),
            (1..=3).contains(&v).then_some(v)
        );
    }
}

#[test]
fn slot_layout_blocks_do_not_overlap() {
    for cap in [
        1,
        2,
        3,
        264,
        50_264,
        MAX_PLAYERS + PROJECTILE_CAP_MAX + DECO_CAP_MAX,
    ] {
        let l = slot_layout(cap);
        assert_eq!(l.pose_offset, FrameHeader::SIZE);
        assert_eq!(l.meta_offset, l.pose_offset + cap * Pose::SIZE);
        assert_eq!(l.stats_offset, l.meta_offset + cap * Meta::SIZE);
        assert!(
            l.trailer_offset >= l.stats_offset + StatsHead::SIZE + MAX_PLAYERS * PlayerStats::SIZE
        );
        assert_eq!(l.trailer_offset + Trailer::SIZE, l.slot_bytes);
        assert_eq!(l.slot_bytes % SLOT_ALIGN, 0);
    }
}

#[test]
fn commands_pack_and_unpack() {
    let c = Command::input(7, buttons::FIRE, i16::MIN, i16::MAX, u16::MAX);
    assert_eq!(c.kind(), Some(CommandKind::Input));
    assert_eq!(c.player(), 7);
    assert_eq!(c.move_q(), (i16::MIN, i16::MAX));
    assert_eq!(c.aim_q(), u16::MAX);
    assert_eq!((c.head, c.move_xy), (0x0701, 0x7fff_8000));
    let join = Command::join(3, true);
    assert_eq!(
        (join.kind(), join.player(), join.buttons),
        (Some(CommandKind::Join), 3, 1)
    );
    assert_eq!(Command::leave(2).kind(), Some(CommandKind::Leave));
    assert_eq!(Command::default().kind(), None);
}
