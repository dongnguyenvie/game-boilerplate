//! T5: `Sim::write_snapshot` (cull + pack) for 8 players + 50k decos, built natively. The budget
//! is for wasm: `scripts/bench-wasm.mjs` measures that one.

// Helpers outside `#[test]` functions are test code too.
#![allow(clippy::unwrap_used)]

#[path = "../../../sim/world/tests/common/mod.rs"]
mod common;

use common::all_bots;
use criterion::{Criterion, criterion_group, criterion_main};
use rb_bin_wasm::Sim;

fn benches(c: &mut Criterion) {
    let mut sim = Sim::with_config(all_bots(50_000)).unwrap();
    for _ in 0..300 {
        sim.step();
    }
    for (name, half_w, half_h) in [
        ("snapshot_write_50k_all_visible", 100.0, 100.0),
        ("snapshot_write_50k_culled", 24.0, 14.0),
    ] {
        c.bench_function(name, |b| {
            b.iter(|| sim.write_snapshot(0.0, 0.0, half_w, half_h, 0))
        });
    }
}

criterion_group!(group, benches);
criterion_main!(group);
