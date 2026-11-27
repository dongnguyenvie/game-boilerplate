//! T4: nothing allocates after `World::new`. `allocation-counter` installs the counting global
//! allocator for this test binary and counts the calling thread only.

mod common;

use allocation_counter::measure;
use common::{all_bots, saved, script};
use rb_sim_contract::{Command, EventKind};
use rb_sim_world::{World, WorldConfig};

fn assert_no_alloc(what: &str, f: impl FnOnce()) {
    let info = measure(f);
    assert_eq!(info.count_total, 0, "{what} allocated: {info:?}");
}

/// Without this, a counter that is not installed would pass every test here.
#[test]
fn the_counter_sees_allocations_and_regrowth() {
    let mut v: Vec<u32> = Vec::new();
    assert!(measure(|| v = std::hint::black_box(Vec::with_capacity(4))).count_total > 0);
    assert!(measure(|| v.extend(std::hint::black_box(0..64))).count_total > 0);
}

#[test]
fn tick_does_not_allocate_with_eight_players_and_50k_decos() {
    let mut world = World::new(all_bots(50_000)).unwrap();
    for _ in 0..60 {
        world.tick();
    }
    let mut kinds = [0u32; 5];
    assert_no_alloc("600 ticks", || {
        for _ in 0..600 {
            world.tick();
            for e in world.events() {
                kinds[e.kind as usize] += 1;
            }
        }
    });
    assert!(kinds[EventKind::Fire as usize] > 0 && kinds[EventKind::Hit as usize] > 0);
}

#[test]
fn apply_with_join_and_leave_does_not_allocate() {
    let replay = script(600, 1_000, 4);
    let mut world = World::new(replay.config()).unwrap();
    let cmds: Vec<Vec<Command>> = (1..=600).map(|t| replay.commands(t).collect()).collect();
    assert_no_alloc("a scripted replay", || {
        for c in &cmds {
            world.apply(c);
            world.tick();
        }
    });
    assert_eq!(world.cmds_rejected(), 3);
}

#[test]
fn a_dry_projectile_pool_does_not_allocate() {
    let cfg = WorldConfig {
        projectile_cap: 2,
        ..all_bots(0)
    };
    let mut world = World::new(cfg).unwrap();
    assert_no_alloc("a full pool", || {
        for _ in 0..1_800 {
            world.tick();
        }
    });
}

#[test]
fn hash_save_load_and_copy_from_do_not_allocate() {
    let mut world = World::new(all_bots(10_000)).unwrap();
    let mut other = World::new(all_bots(10_000)).unwrap();
    for _ in 0..120 {
        world.tick();
    }
    let source = saved(&world);
    let mut buffer = Vec::with_capacity(world.state_size_max() as usize);
    assert_no_alloc("hash, save, load, copy_from", || {
        for _ in 0..30 {
            std::hint::black_box(world.state_hash());
            std::hint::black_box(world.state_size_max());
            world.save_into(&mut buffer);
            other.load(&buffer).unwrap();
            other.load(&source).unwrap();
            other.tick();
            other.copy_from(&world);
            world.tick();
        }
    });
}

/// A clone keeps the capacities of the buffers that grow, so it is a valid rollback target.
#[test]
fn a_clone_does_not_allocate_when_it_ticks() {
    let source = World::new(all_bots(1_000)).unwrap();
    let mut clone = source.clone();
    assert_no_alloc("ticking a clone", || {
        for _ in 0..900 {
            clone.tick();
        }
    });
}
