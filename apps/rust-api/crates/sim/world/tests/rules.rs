//! T3: the arena rules, driven through commands.

// Helpers outside `#[test]` functions are test code too.
#![allow(clippy::unwrap_used)]

mod common;

use rb_sim_contract::{Command, EventKind, Kind, buttons, player_flags};
use rb_sim_math::{PI, angle_to_u16, len2, sqrt};
use rb_sim_world::{TUNING, World, WorldConfig, WorldError};

/// Humans only, 60 Hz: player i stands on spawn point i, at angle i * 45 degrees, radius 35.
fn arena(connected_mask: u8) -> World {
    World::new(WorldConfig {
        deco_count: 0,
        bot_mask: 0,
        connected_mask,
        ..WorldConfig::default()
    })
    .unwrap()
}

fn walk(world: &mut World, p: u8, mx: i16, my: i16, ticks: u32) {
    world.apply(&[Command::input(p, 0, mx, my, 0)]);
    for _ in 0..ticks {
        world.tick();
    }
}

fn count(world: &World, kind: EventKind) -> usize {
    world
        .events()
        .iter()
        .filter(|e| e.kind == kind as u32)
        .count()
}

#[test]
fn config_limits() {
    let err = |cfg| World::new(cfg).err();
    let base = WorldConfig::default();
    assert_eq!(
        err(WorldConfig {
            tick_hz: 59,
            ..base
        }),
        Some(WorldError::TickHz(59))
    );
    assert_eq!(
        err(WorldConfig {
            deco_count: 65_537,
            ..base
        }),
        Some(WorldError::DecoCount(65_537))
    );
    for cap in [0, 4_097] {
        assert_eq!(
            err(WorldConfig {
                projectile_cap: cap,
                ..base
            }),
            Some(WorldError::ProjectileCap(cap))
        );
    }
    assert_eq!(
        err(WorldConfig {
            deco_count: 65_536,
            projectile_cap: 4_096,
            ..base
        }),
        None
    );
}

#[test]
fn movement_has_the_tuned_speed_and_stops_at_the_wall() {
    let mut w = arena(0b0000_0001);
    let x = w.players().x[0];
    walk(&mut w, 0, i16::MAX, 0, 60);
    assert!((w.players().x[0] - x - TUNING.player_speed).abs() < 1.0e-3);
    walk(&mut w, 0, i16::MAX, 0, 600);
    assert_eq!(w.players().x[0], 50.0 - TUNING.player_radius);
}

#[test]
fn diagonal_movement_is_not_faster() {
    let mut w = arena(0b0000_0001);
    walk(&mut w, 0, -i16::MAX, i16::MAX, 1);
    let speed = len2(w.players().vx[0], w.players().vy[0]);
    assert!(
        (speed - TUNING.player_speed * TUNING.player_speed).abs() < 1.0e-3,
        "{speed}"
    );
}

#[test]
fn pillars_push_players_out() {
    // Player 1 spawns diagonally outside the pillar at (20, 20) and walks into it, then slides.
    let mut w = arena(0b0000_0010);
    for (mx, my) in [(-i16::MAX, -i16::MAX), (-i16::MAX, -i16::MAX / 3)] {
        w.apply(&[Command::input(1, 0, mx, my, 0)]);
        for _ in 0..400 {
            w.tick();
            let (x, y) = (w.players().x[1], w.players().y[1]);
            for wall in w.arena().walls() {
                let dx = x - x.max(wall.min_x).min(wall.max_x);
                let dy = y - y.max(wall.min_y).min(wall.max_y);
                let gap = sqrt(len2(dx, dy));
                assert!(
                    gap >= TUNING.player_radius - 1.0e-3,
                    "inside a wall at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn fire_respects_the_cooldown() {
    let mut w = arena(0b0000_0001);
    // 0.125 s at 60 Hz, rounded half up: 8 ticks.
    w.apply(&[Command::input(0, buttons::FIRE, 0, 0, angle_to_u16(PI))]);
    let mut shots = Vec::new();
    for t in 1..=41 {
        w.tick();
        if count(&w, EventKind::Fire) == 1 {
            shots.push(t);
        }
    }
    assert_eq!(shots, [1, 9, 17, 25, 33, 41]);
}

#[test]
fn a_projectile_lives_one_second_and_frees_its_slot() {
    let mut w = arena(0b0000_0001);
    w.apply(&[Command::input(0, buttons::FIRE, 0, 0, angle_to_u16(PI))]);
    w.tick();
    assert_eq!(w.projectiles().live, 1);
    assert_eq!(w.projectiles().teleport[0], 1);
    let generation = w.projectiles().generation[0];
    w.apply(&[Command::input(0, 0, 0, 0, angle_to_u16(PI))]);
    let mut lived = 1;
    while w.projectiles().live > 0 {
        w.tick();
        assert_eq!(w.projectiles().teleport[0], 0);
        lived += 1;
    }
    assert_eq!(lived, 60);
    assert_eq!(w.projectiles().free.len() as u32, w.projectiles().cap);
    assert_eq!(w.projectiles().generation[0], generation);
}

#[test]
fn a_full_projectile_pool_drops_shots_without_growing() {
    let cfg = WorldConfig {
        projectile_cap: 3,
        bot_mask: 0,
        deco_count: 0,
        ..WorldConfig::default()
    };
    let mut w = World::new(cfg).unwrap();
    for p in 0..8 {
        w.apply(&[Command::input(
            p,
            buttons::FIRE,
            0,
            0,
            angle_to_u16(f32::from(p) * PI / 4.0),
        )]);
    }
    w.tick();
    assert_eq!(w.projectiles().live, 3);
    assert_eq!(count(&w, EventKind::Fire), 3);
    assert!(w.projectiles().free.is_empty());
}

#[test]
fn hits_kill_score_respawn_and_invulnerability() {
    // Player 0 at (35, 0) walks to 8 units from player 4 at (-35, 0).
    let mut w = arena(0b0001_0001);
    walk(&mut w, 0, -i16::MAX, 0, 620);
    let west = angle_to_u16(PI);
    w.apply(&[Command::input(0, buttons::FIRE, 0, 0, west)]);

    let mut hits = 0;
    let mut hp = TUNING.hp_max;
    for _ in 0..200 {
        w.tick();
        if count(&w, EventKind::Hit) == 1 {
            hits += 1;
            hp -= TUNING.damage;
            assert_eq!(w.players().hp[4], hp);
        }
        if count(&w, EventKind::Kill) == 1 {
            break;
        }
    }
    assert_eq!(hits, 4);
    assert!(!w.players().is_alive(4));
    assert_eq!((w.players().kills[0], w.players().deaths[4]), (1, 1));
    let kill = w
        .events()
        .iter()
        .find(|e| e.kind == EventKind::Kill as u32)
        .unwrap();
    assert_eq!((kill.a, kill.b, kill.tick), (0, 4, w.tick_count()));

    // 2 s at 60 Hz. The kill tick runs respawn::run too, so 119 more ticks bring the player back.
    w.apply(&[Command::input(0, 0, 0, 0, west)]);
    for _ in 0..118 {
        w.tick();
        assert!(!w.players().is_alive(4));
    }
    w.tick();
    assert!(w.players().is_alive(4));
    assert_eq!(count(&w, EventKind::Respawn), 1);
    assert_ne!(w.players().teleport & (1 << 4), 0);
    assert_eq!(w.players().hp[4], TUNING.hp_max);
    assert!(w.players().has(4, player_flags::INVULN));
    assert_eq!(w.players().invuln[4], 60);
    for _ in 0..60 {
        w.tick();
    }
    assert!(!w.players().has(4, player_flags::INVULN));
}

#[test]
fn spawn_invulnerability_blocks_hits() {
    let mut w = arena(0b0001_0001);
    walk(&mut w, 0, -i16::MAX, 0, 620);
    // Rejoin the target next to the shooter's line: it is invulnerable for 60 ticks.
    w.apply(&[Command::leave(4), Command::join(4, false)]);
    w.apply(&[Command::input(0, buttons::FIRE, 0, 0, angle_to_u16(PI))]);
    for _ in 0..59 {
        w.tick();
        assert_eq!(w.players().hp[4], TUNING.hp_max);
    }
}

#[test]
fn invalid_commands_are_counted_and_skipped() {
    let mut w = arena(0b0000_0001);
    let before = w.players().x;
    w.apply(&[
        Command::input(8, 0, 1, 1, 0),
        Command::input(1, 0, 1, 1, 0),
        Command::leave(1),
        Command::join(0, false),
        Command::default(),
    ]);
    assert_eq!(w.cmds_rejected(), 5);
    assert_eq!(w.players().x, before);
}

#[test]
fn join_and_leave() {
    let mut w = arena(0b0000_0001);
    assert!(!w.players().is_connected(5));
    w.apply(&[Command::join(5, true)]);
    w.tick();
    assert!(w.players().is_alive(5));
    assert!(
        w.players()
            .has(5, player_flags::CONNECTED | player_flags::BOT)
    );
    assert_ne!(w.players().teleport & (1 << 5), 0);
    assert_eq!(w.events().len(), 0, "join emits no event");
    w.apply(&[Command::leave(5)]);
    w.tick();
    assert!(!w.players().is_connected(5) && !w.players().is_alive(5));
}

#[test]
fn bots_are_deterministic_and_act() {
    let run = || {
        let mut w = World::new(common::all_bots(0)).unwrap();
        let mut fired = 0;
        for _ in 0..1_200 {
            w.tick();
            fired += count(&w, EventKind::Fire);
        }
        (
            w.state_hash(),
            fired,
            w.players().kills.iter().sum::<u32>(),
            w.cmds_rejected(),
        )
    };
    let first = run();
    assert_eq!(first, run());
    assert!(first.1 > 0 && first.2 > 0, "{first:?}");
    assert_eq!(first.3, 0);
}

#[test]
fn decorations_stay_in_the_arena_and_only_moving_kinds_move() {
    let cfg = WorldConfig {
        deco_count: 1_003,
        ..WorldConfig::default()
    };
    let mut w = World::new(cfg).unwrap();
    let d = w.decos();
    let counts: Vec<u32> = d.ranges.iter().map(|r| r.count).collect();
    // 40/30/20/10 %, the remainder going to rocks.
    assert_eq!(counts, [403, 300, 200, 100]);
    assert_eq!(d.ranges[0].kind, Kind::DecoRock as u32);
    let moving = d.moving();
    let (x, y) = (d.x.clone(), d.y.clone());
    for _ in 0..6_000 {
        w.tick();
    }
    let d = w.decos();
    assert_eq!(d.x[..moving.start], x[..moving.start]);
    assert_eq!(d.y[..moving.start], y[..moving.start]);
    assert!(moving.clone().all(|i| d.x[i] != x[i] || d.y[i] != y[i]));
    for i in moving {
        assert!(d.x[i].abs() <= 49.5 && d.y[i].abs() <= 49.5);
        assert!(d.rot[i] > -PI && d.rot[i] <= PI);
    }
    for i in d.crystals() {
        assert!((0.25..=0.75).contains(&d.z[i]));
    }
}
