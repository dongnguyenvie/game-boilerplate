//! Save/load and `copy_from`: the restored world equals the source and stays equal.

// Helpers outside `#[test]` functions are test code too.
#![allow(clippy::unwrap_used)]

mod common;

use common::{all_bots, saved, script};
use rb_sim_contract::{Command, Event};
use rb_sim_rng::Pcg32;
use rb_sim_world::{World, WorldConfig, WorldError};

const DECOS: u32 = 3_000;

/// Words `World::walk` writes before the player arrays: tick, 5 config words, 2 rng states.
const HEADER_WORDS: usize = 1 + 5 + 4 + 4;

fn event_words(world: &World) -> Vec<[u32; 6]> {
    let words = |e: &Event| [e.kind, e.tick, e.x.to_bits(), e.y.to_bits(), e.a, e.b];
    world.events().iter().map(words).collect()
}

/// Ticks both and compares the hash and the events each time.
fn stay_equal(a: &mut World, b: &mut World, ticks: u32) {
    for _ in 0..ticks {
        a.tick();
        b.tick();
        assert_eq!(a.state_hash(), b.state_hash(), "tick {}", a.tick_count());
        assert_eq!(event_words(a), event_words(b));
        assert_eq!(a.cmds_rejected(), b.cmds_rejected());
    }
}

/// A busy world with projectiles in flight.
fn busy(ticks: u32) -> World {
    let mut world = World::new(all_bots(DECOS)).unwrap();
    for _ in 0..ticks {
        world.tick();
    }
    while world.projectiles().live == 0 {
        world.tick();
    }
    world
}

#[test]
fn load_restores_the_saved_world_at_many_points() {
    let replay = script(900, DECOS, 21);
    let mut source = World::new(replay.config()).unwrap();
    // The target has its own history, so nothing can survive from it by accident.
    let mut target = World::new(replay.config()).unwrap();
    for _ in 0..333 {
        target.tick();
    }
    for t in 1..=replay.ticks {
        replay.step(&mut source, t);
        // Includes the Leave and Join ticks of the script.
        if t % 37 != 0 && t != 150 && t != 240 {
            continue;
        }
        let bytes = saved(&source);
        assert!(bytes.len() <= source.state_size_max() as usize);
        target.load(&bytes).unwrap();
        assert_eq!(target.state_hash(), source.state_hash(), "tick {t}");
        assert_eq!(saved(&target), bytes);
        assert!(target.events().is_empty(), "load clears the events");
        let mut a = source.clone();
        stay_equal(&mut a, &mut target, 45);
    }
}

/// A Join before the save is still pending (`joined`): it must show as a teleport after load.
#[test]
fn a_pending_join_survives_save_and_load() {
    let mut source = busy(60);
    source.apply(&[Command::leave(3)]);
    source.apply(&[Command::join(3, true)]);
    let mut target = World::new(*source.config()).unwrap();
    target.load(&saved(&source)).unwrap();
    source.tick();
    target.tick();
    assert_ne!(target.players().teleport & (1 << 3), 0);
    assert_eq!(source.state_hash(), target.state_hash());
}

#[test]
fn load_accepts_a_world_made_with_other_masks() {
    let source = busy(100);
    let cfg = WorldConfig {
        bot_mask: 0,
        connected_mask: 0,
        ..*source.config()
    };
    let mut target = World::new(cfg).unwrap();
    target.load(&saved(&source)).unwrap();
    assert_eq!(target.state_hash(), source.state_hash());
}

#[test]
fn state_size_max_is_the_longest_save() {
    let mut world = World::new(all_bots(DECOS)).unwrap();
    // With no shot in flight the free stack is full.
    assert_eq!(saved(&world).len(), world.state_size_max() as usize);
    let max = world.state_size_max();
    for _ in 0..600 {
        world.tick();
        assert_eq!(world.state_size_max(), max);
        assert_eq!(
            saved(&world).len() as u32,
            max - world.projectiles().live * 4
        );
    }
}

fn reject(target: &mut World, bytes: &[u8], want: WorldError) {
    let before = saved(target);
    assert_eq!(target.load(bytes), Err(want));
    assert_eq!(saved(target), before, "a refused load changes nothing");
}

#[test]
fn bad_bytes_are_refused_and_change_nothing() {
    let source = busy(120);
    let good = saved(&source);
    let mut target = busy(10);

    reject(&mut target, &[], WorldError::StateSize);
    reject(&mut target, &good[..good.len() - 1], WorldError::StateSize);
    reject(&mut target, &good[..good.len() - 4], WorldError::StateSize);
    let mut long = good.clone();
    long.extend_from_slice(&[0; 4]);
    reject(&mut target, &long, WorldError::StateSize);

    // Words 1..=5 are the config.
    for word in 1..=5 {
        let mut other = good.clone();
        other[word * 4] ^= 1;
        reject(&mut target, &other, WorldError::StateConfig);
    }

    // The projectile block follows the players: 4 float arrays, life, then owner.
    let player_words = 13 * 8 + 2 + 8 * 4 + 4 * 8;
    let cap = source.projectiles().cap as usize;
    let owner_at = (HEADER_WORDS + player_words + 5 * cap) * 4;
    let mut owner = good.clone();
    owner[owner_at..owner_at + 4].copy_from_slice(&8u32.to_le_bytes());
    reject(&mut target, &owner, WorldError::StateValue);

    // The free stack length comes after owner, generation and teleport. Duplicate its first slot.
    let free_at = (HEADER_WORDS + player_words + 8 * cap) * 4;
    let mut twice = good.clone();
    twice.copy_within(free_at + 4..free_at + 8, free_at + 8);
    reject(&mut target, &twice, WorldError::StateValue);
}

/// The bytes may come from the network: any single bad word is either refused with the world
/// unchanged, or gives a world that ticks without a panic.
#[test]
fn corrupted_saves_never_panic() {
    let cfg = WorldConfig {
        deco_count: 16,
        projectile_cap: 32,
        ..all_bots(0)
    };
    let mut source = World::new(cfg).unwrap();
    for _ in 0..200 {
        source.tick();
    }
    let good = saved(&source);
    let words = good.len() / 4;
    let mut rng = Pcg32::new(0xBAD, 1);
    let (mut accepted, mut refused) = (0, 0);
    let mut target = World::new(cfg).unwrap();
    for round in 0..words * 12 {
        let at = (round % words) * 4;
        let value = match round / words {
            0 => 0,
            1 => 1,
            2 => 7,
            3 => 8,
            4 => 31,
            5 => 32,
            6 => 255,
            7 => 65_535,
            8 => u32::MAX,
            9 => f32::NAN.to_bits(),
            10 => f32::INFINITY.to_bits(),
            _ => rng.next_u32(),
        };
        let mut bytes = good.clone();
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        let before = target.state_hash();
        if target.load(&bytes).is_ok() {
            accepted += 1;
            for _ in 0..90 {
                target.tick();
            }
        } else {
            refused += 1;
            assert_eq!(target.state_hash(), before);
        }
    }
    assert!(accepted > 0 && refused > 0, "{accepted} / {refused}");
}

#[test]
fn copy_from_makes_an_equal_world() {
    let source = busy(400);
    let mut target = busy(77);
    assert_ne!(target.state_hash(), source.state_hash());
    target.copy_from(&source);
    assert_eq!(target.state_hash(), source.state_hash());
    assert_eq!(saved(&target), saved(&source));
    assert_eq!(
        event_words(&target),
        event_words(&source),
        "events are copied too"
    );
    assert_eq!(target.events_dropped(), source.events_dropped());
    stay_equal(&mut source.clone(), &mut target, 600);
}

#[test]
fn copy_from_and_load_agree() {
    let source = busy(400);
    let mut copied = busy(3);
    let mut loaded = busy(5);
    copied.copy_from(&source);
    loaded.load(&saved(&source)).unwrap();
    stay_equal(&mut copied, &mut loaded, 600);
}

/// Rollback: restore an earlier copy, replay the same inputs, get the same hashes.
#[test]
fn a_rolled_back_world_replays_to_the_same_hashes() {
    let replay = script(600, DECOS, 8);
    let mut world = World::new(replay.config()).unwrap();
    let mut checkpoint = world.clone();
    let mut hashes = Vec::new();
    for t in 1..=replay.ticks {
        replay.step(&mut world, t);
        hashes.push(world.state_hash());
        if t % 16 == 0 {
            world.copy_from(&checkpoint);
            for r in t - 15..=t {
                replay.step(&mut world, r);
                assert_eq!(
                    world.state_hash(),
                    hashes[r as usize - 1],
                    "replayed tick {r}"
                );
            }
            checkpoint.copy_from(&world);
        }
    }
    assert_eq!(hashes, replay.run());
}

#[test]
#[should_panic(expected = "different configs")]
fn copy_from_refuses_another_config() {
    let other = World::new(all_bots(DECOS + 1)).unwrap();
    World::new(all_bots(DECOS)).unwrap().copy_from(&other);
}
