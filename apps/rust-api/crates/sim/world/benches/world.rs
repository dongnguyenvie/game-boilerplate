//! T5: tick, hash, save/load and copy_from at 8 players + 50k decos, and the online (no deco)
//! world of the rollback budgets (docs/specs/server.md §2). `scripts/bench-gate.mjs` reads the
//! medians; a renamed bench must be renamed in `bench-gate.json`.

// Helpers outside `#[test]` functions are test code too.
#![allow(clippy::unwrap_used)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::hint::black_box;

use common::{all_bots, saved};
use criterion::{Criterion, criterion_group, criterion_main};
use rb_sim_contract::{Command, buttons};
use rb_sim_world::{World, WorldConfig};

/// Past the spawn invulnerability, with shots in the air.
fn warm(cfg: WorldConfig) -> World {
    let mut world = World::new(cfg).unwrap();
    for _ in 0..300 {
        world.tick();
    }
    world
}

/// The online world: 8 humans, all firing in a spread, no decorations.
fn arena8() -> World {
    let mut world = World::new(WorldConfig {
        deco_count: 0,
        bot_mask: 0,
        ..WorldConfig::default()
    })
    .unwrap();
    for p in 0..8 {
        world.apply(&[Command::input(p, buttons::FIRE, 0, 0, u16::from(p) * 7_919)]);
    }
    for _ in 0..300 {
        world.tick();
    }
    world
}

fn benches(c: &mut Criterion) {
    let mut world = warm(all_bots(50_000));
    c.bench_function("world_tick_50k", |b| b.iter(|| world.tick()));

    let world = warm(all_bots(50_000));
    c.bench_function("state_hash_50k", |b| {
        b.iter(|| black_box(&world).state_hash())
    });

    let mut buffer = Vec::with_capacity(world.state_size_max() as usize);
    c.bench_function("save_into_50k", |b| {
        b.iter(|| black_box(&world).save_into(&mut buffer))
    });

    let bytes = saved(&world);
    let mut target = world.clone();
    c.bench_function("load_50k", |b| {
        b.iter(|| target.load(black_box(&bytes)).unwrap())
    });
    c.bench_function("copy_from_50k", |b| {
        b.iter(|| target.copy_from(black_box(&world)))
    });

    let online = arena8();
    let mut target = online.clone();
    c.bench_function("copy_from_arena8", |b| {
        b.iter(|| target.copy_from(black_box(&online)))
    });

    // One predicted step: apply + tick + copy_from.
    let mut online = arena8();
    let mut copy = online.clone();
    let input = [Command::input(0, buttons::FIRE, 1_000, -1_000, 5)];
    c.bench_function("predict_step_arena8", |b| {
        b.iter(|| {
            online.apply(&input);
            online.tick();
            copy.copy_from(&online);
        })
    });
}

criterion_group!(group, benches);
criterion_main!(group);
