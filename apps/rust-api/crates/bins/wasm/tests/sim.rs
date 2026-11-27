//! The browser layer, natively: the golden replays through `InputMerger`, culling that cannot
//! touch the state, the snapshot image and the merger rules.

#[path = "../../../sim/world/tests/common/mod.rs"]
mod common;

use common::{Replay, all_bots};
use rb_bin_wasm::{InputMerger, SYSTEM_CAP, Sim};
use rb_sim_contract::{
    Command, FrameHeader, Layout, MAX_PLAYERS, Meta, Pose, RENDER_CONTRACT_VERSION, StatsHead,
    buttons, meta_flags, slot_layout,
};
use rb_sim_world::World;

#[test]
fn the_golden_replays_hold_through_the_merger() {
    for text in [
        include_str!("../../../sim/world/tests/fixtures/replay-small.txt"),
        include_str!("../../../sim/world/tests/fixtures/replay-50k.txt"),
    ] {
        let replay = Replay::parse(text);
        let mut world = World::new(replay.config()).unwrap();
        let mut merger = InputMerger::default();
        let mut out = Vec::with_capacity(SYSTEM_CAP + MAX_PLAYERS as usize);
        let mut hashes = replay.hashes.iter().peekable();
        for t in 1..=replay.ticks {
            replay.commands(t).for_each(|c| merger.push(c));
            merger.drain(&mut out);
            world.apply(&out);
            world.tick();
            if let Some(&&(at, want)) = hashes.peek().filter(|h| h.0 == t) {
                assert_eq!(world.state_hash(), want, "tick {at}");
                hashes.next();
            }
        }
        assert!(hashes.next().is_none());
    }
}

fn word(sim: &Sim, byte: usize) -> u32 {
    sim.snapshot()[byte / 4]
}

#[test]
fn culling_changes_visibility_and_never_the_state() {
    let mut wide = Sim::with_config(all_bots(5_000)).unwrap();
    let mut narrow = Sim::with_config(all_bots(5_000)).unwrap();
    let mut world = World::new(all_bots(5_000)).unwrap();
    for _ in 0..300 {
        wide.step();
        narrow.step();
        world.tick();
        wide.write_snapshot(0.0, 0.0, 1_000.0, 1_000.0, 0);
        narrow.write_snapshot(10.0, -5.0, 8.0, 6.0, 0);
    }
    assert_eq!(wide.world().state_hash(), world.state_hash());
    assert_eq!(narrow.world().state_hash(), world.state_hash());
    let visible = |s: &Sim| word(s, core::mem::offset_of!(FrameHeader, visible_count));
    assert!(visible(&narrow) > 0 && visible(&narrow) < visible(&wide));
}

#[test]
fn the_snapshot_image_matches_the_world() {
    let mut sim = Sim::with_config(all_bots(2_000)).unwrap();
    for _ in 0..200 {
        sim.step();
        sim.write_snapshot(0.0, 0.0, 1_000.0, 1_000.0, 0);
    }
    let w = sim.world();
    let layout = slot_layout(MAX_PLAYERS + w.projectiles().cap + w.decos().count);
    assert_eq!(sim.snapshot_len(), layout.slot_bytes);
    let header = |off: usize| word(&sim, off);
    assert_eq!(header(core::mem::offset_of!(FrameHeader, seq_begin)), 0);
    assert_eq!(
        header(core::mem::offset_of!(FrameHeader, contract_version)),
        RENDER_CONTRACT_VERSION
    );
    assert_eq!(header(core::mem::offset_of!(FrameHeader, tick)), 200);
    assert_eq!(
        word(&sim, layout.trailer_offset as usize),
        0,
        "JS owns seq_end"
    );

    let alive = (0..8).filter(|&p| w.players().is_alive(p)).count() as u32;
    assert_eq!(
        header(core::mem::offset_of!(FrameHeader, visible_count)),
        alive + w.projectiles().live + w.decos().count
    );
    let base = (MAX_PLAYERS + w.projectiles().cap) as usize;
    for i in 0..w.decos().count as usize {
        let pose = layout.pose_offset as usize + (base + i) * Pose::SIZE as usize;
        assert_eq!(word(&sim, pose), w.decos().x[i].to_bits(), "deco {i} x");
        assert_eq!(word(&sim, pose + 4), w.decos().y[i].to_bits());
        let meta = layout.meta_offset as usize + (base + i) * Meta::SIZE as usize;
        assert_eq!(word(&sim, meta), u32::from(w.decos().kind[i]));
        assert_eq!(word(&sim, meta + 12), meta_flags::VISIBLE);
    }
    let stats = layout.stats_offset as usize;
    assert_eq!(
        word(&sim, stats + core::mem::offset_of!(StatsHead, entity_total)),
        MAX_PLAYERS + w.projectiles().live + w.decos().count
    );
}

#[test]
fn the_merger_keeps_the_last_input_and_every_click() {
    let mut merger = InputMerger::default();
    let mut out = Vec::with_capacity(SYSTEM_CAP + MAX_PLAYERS as usize);
    merger.push(Command::input(1, buttons::FIRE, 10, 0, 1));
    merger.push(Command::leave(2));
    merger.push(Command::input(0, 0, 1, 1, 1));
    merger.push(Command::input(1, 0, 20, 0, 2));
    merger.push(Command::join(2, true));
    merger.drain(&mut out);
    assert_eq!(
        out,
        [
            Command::leave(2),
            Command::join(2, true),
            Command::input(0, 0, 1, 1, 1),
            Command::input(1, buttons::FIRE, 20, 0, 2),
        ]
    );
    merger.drain(&mut out);
    assert!(out.is_empty());
}
