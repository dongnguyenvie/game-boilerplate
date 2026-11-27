//! T4 for the wasm layer, built natively: `Sim::step` + `Sim::write_snapshot`, and the input
//! merger with real commands. (Natively nothing can write `Sim`'s input staging words without
//! `unsafe`, so `push_inputs` feeds it zero commands here, which the world rejects; real commands
//! go through the merger below, and through `Sim` in `scripts/check-wasm-hash.mjs`.)

#[path = "../../../sim/world/tests/common/mod.rs"]
mod common;

use allocation_counter::measure;
use common::{all_bots, script};
use rb_bin_wasm::{InputMerger, SYSTEM_CAP, Sim};
use rb_sim_contract::{Command, MAX_PLAYERS};
use rb_sim_world::World;

#[test]
fn the_counter_sees_allocations() {
    assert!(measure(|| drop(std::hint::black_box(vec![1u8; 64]))).count_total > 0);
}

#[test]
fn step_and_write_snapshot_do_not_allocate() {
    let mut sim = Sim::with_config(all_bots(50_000)).unwrap();
    let frame = |sim: &mut Sim, i: u32| {
        sim.push_inputs(if i.is_multiple_of(100) { 256 } else { 2 });
        sim.step();
        // A camera that sweeps the arena, then sees all of it.
        let x = (i % 100) as f32 - 50.0;
        let half = if i.is_multiple_of(2) { 20.0 } else { 100.0 };
        sim.write_snapshot(x, 0.0, half, half, 0);
    };
    for i in 0..60 {
        frame(&mut sim, i);
    }
    let info = measure(|| {
        for i in 60..660 {
            frame(&mut sim, i);
        }
    });
    assert_eq!(info.count_total, 0, "{info:?}");
    assert_eq!(sim.tick(), 660);
}

#[test]
fn the_input_merger_does_not_allocate() {
    let replay = script(600, 100, 6);
    let cmds: Vec<Vec<Command>> = (1..=600).map(|t| replay.commands(t).collect()).collect();
    let mut world = World::new(replay.config()).unwrap();
    let mut merger = InputMerger::default();
    let mut out = Vec::with_capacity(SYSTEM_CAP + MAX_PLAYERS as usize);
    let info = measure(|| {
        for tick in &cmds {
            for &c in tick {
                merger.push(c);
            }
            // A flood past the system queue's capacity is dropped, not grown.
            for _ in 0..SYSTEM_CAP + 1 {
                merger.push(Command::default());
            }
            merger.drain(&mut out);
            world.apply(&out);
            world.tick();
        }
    });
    assert_eq!(info.count_total, 0, "{info:?}");
    assert!(merger.dropped > 0);
}
