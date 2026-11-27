//! T3: the same inputs give the same state, every tick.

mod common;

use common::{all_bots, saved, script};
use rb_sim_world::{World, WorldConfig};

#[test]
fn two_runs_agree_on_every_tick() {
    let replay = script(1_200, 5_000, 77);
    assert_eq!(replay.run(), replay.run());
}

#[test]
fn two_runs_agree_at_30_hz() {
    let mut replay = script(600, 1_000, 3);
    replay.tick_hz = 30;
    assert_eq!(replay.run(), replay.run());
}

#[test]
fn two_worlds_in_lockstep_agree_on_bytes_and_events() {
    let mut a = World::new(all_bots(2_000)).unwrap();
    let mut b = World::new(all_bots(2_000)).unwrap();
    for _ in 0..1_800 {
        a.tick();
        b.tick();
        assert_eq!(a.state_hash(), b.state_hash(), "tick {}", a.tick_count());
        assert_eq!(a.events().len(), b.events().len());
    }
    assert_eq!(saved(&a), saved(&b));
}

#[test]
fn a_world_on_another_thread_agrees() {
    let replay = script(600, 2_000, 11);
    let here = replay.run();
    let there = std::thread::spawn(move || replay.run()).join().unwrap();
    assert_eq!(here, there);
}

#[test]
fn the_seed_and_the_inputs_change_the_hash() {
    let hash = |seed| {
        let cfg = WorldConfig {
            seed,
            deco_count: 100,
            ..WorldConfig::default()
        };
        World::new(cfg).unwrap().state_hash()
    };
    assert_ne!(hash(1), hash(2));
    assert_ne!(hash(1), hash(1 | (1 << 32)), "the high seed word counts");

    let replay = script(300, 100, 5);
    let mut changed = script(300, 100, 5);
    changed.cmds[0].1.aim ^= 1;
    // One bit of one input: a later input may overwrite it, so compare the whole trace.
    assert_ne!(replay.run(), changed.run());
}
