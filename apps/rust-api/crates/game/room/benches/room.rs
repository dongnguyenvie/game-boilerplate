//! B2 (`docs/specs/server.md` §10): 40 arena8 rooms, then 40 arena8-sync rooms, each with 8 real
//! client sessions over the simulated LAN of the room tests. Only the room's `step` + `publish`
//! are timed (the clients and the network are not). Prints step and publish p50/p99 per tick and
//! the share of a tick the 40 rooms take (the shard's busy %, without its loop overhead);
//! criterion records the mean time of one tick of all 40 rooms. `scripts/bench-gate.mjs` reads
//! the medians.
#![allow(clippy::unwrap_used, clippy::print_stdout)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::Duration;

use common::{ARENA8, Net, SYNC8, Sim, busy_input};
use criterion::{Criterion, criterion_group, criterion_main};
use rb_game_room::{ModeSpec, RoomDefaults};

const ROOMS: usize = 40;

fn rooms(mode: &'static ModeSpec) -> Vec<Sim> {
    (0..ROOMS)
        .map(|r| {
            let mut sim = Sim::new(mode, RoomDefaults::default(), r as u64 + 1);
            for slot in 0..8 {
                sim.connect(slot, Net::LAN, busy_input);
            }
            // Past the joins and the first full sends.
            sim.run_ms(2_000);
            sim.time_room = true;
            sim
        })
        .collect()
}

fn pct(v: &mut [u64], p: f64) -> u64 {
    v.sort_unstable();
    v[((v.len() - 1) as f64 * p) as usize]
}

fn run(c: &mut Criterion, name: &str, mode: &'static ModeSpec) {
    let mut sims = rooms(mode);
    let tick_ms = 1_000 / u64::from(mode.world.tick_hz);
    c.bench_function(name, |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                for sim in &mut sims {
                    let before: u64 = sim.step_ns.iter().chain(&sim.publish_ns).sum();
                    // One room tick (and its clients).
                    let t = sim.room.tick();
                    while sim.room.tick() == t {
                        sim.tick_ms();
                    }
                    let after: u64 = sim.step_ns.iter().chain(&sim.publish_ns).sum();
                    total += Duration::from_nanos(after - before);
                    // Keep the history short; the per-tick numbers are read below.
                    if sim.step_ns.len() > 50_000 {
                        sim.step_ns.drain(..25_000);
                        sim.publish_ns.drain(..25_000);
                    }
                }
            }
            total
        });
    });
    let mut step: Vec<u64> = sims
        .iter()
        .flat_map(|s| s.step_ns.iter().copied())
        .collect();
    let mut publish: Vec<u64> = sims
        .iter()
        .flat_map(|s| s.publish_ns.iter().copied())
        .collect();
    let mean = (step.iter().sum::<u64>() + publish.iter().sum::<u64>()) / step.len().max(1) as u64;
    let busy = mean as f64 * ROOMS as f64 / (tick_ms as f64 * 1e6) * 100.0;
    let frames: u64 = sims
        .iter()
        .flat_map(|s| s.pubs.iter())
        .map(|p| u64::from(p.frames))
        .sum();
    let bytes: u64 = sims
        .iter()
        .flat_map(|s| s.pubs.iter())
        .map(|p| u64::from(p.bytes))
        .sum();
    let drops: u64 = sims
        .iter()
        .flat_map(|s| s.pubs.iter())
        .map(|p| u64::from(p.drops))
        .sum();
    println!(
        "{name}: {} room ticks; step p50 {} / p99 {} ns; publish p50 {} / p99 {} ns; busy {busy:.2} % of one core; {} B per frame; {drops} drops",
        step.len(),
        pct(&mut step, 0.5),
        pct(&mut step, 0.99),
        pct(&mut publish, 0.5),
        pct(&mut publish, 0.99),
        bytes / frames.max(1),
    );
}

fn all(c: &mut Criterion) {
    run(c, "room_tick_40_arena8", &ARENA8);
    run(c, "room_tick_40_sync8", &SYNC8);
}

criterion_group!(benches, all);
criterion_main!(benches);
