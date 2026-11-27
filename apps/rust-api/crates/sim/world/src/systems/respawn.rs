//! Respawn timers of the dead, invulnerability timers of the living.

use rb_sim_contract::{EventKind, SpawnPoint, player_flags};
use rb_sim_math::{angle_from_u16, angle_to_u16};

use crate::config::TUNING;
use crate::state::{PLAYERS, Players};
use crate::world::WorldParts;

pub(crate) fn run(w: &mut WorldParts) {
    let tick = w.event_tick();
    for p in 0..PLAYERS {
        if !w.players.is_connected(p) {
            continue;
        }
        if w.players.is_alive(p) {
            w.players.invuln[p] = w.players.invuln[p].saturating_sub(1);
            if w.players.invuln[p] == 0 {
                w.players.flags[p] &= !player_flags::INVULN;
            }
            continue;
        }
        w.players.respawn[p] = w.players.respawn[p].saturating_sub(1);
        if w.players.respawn[p] != 0 {
            continue;
        }
        let count = w.arena.spawns().len() as u32;
        let point = w.arena.spawns()[w.rng_respawn.below(count) as usize];
        spawn(&mut w.players, p, point, w.ticks.invuln);
        w.players.teleport |= 1 << p;
        w.events
            .push(EventKind::Respawn, tick, (point.x, point.y), p as u32, 0);
    }
}

/// Puts player `p` alive at `point` with full hp. The caller marks the teleport bit.
pub(crate) fn spawn(players: &mut Players, p: usize, point: SpawnPoint, invuln_ticks: u32) {
    players.x[p] = point.x;
    players.y[p] = point.y;
    players.vx[p] = 0.0;
    players.vy[p] = 0.0;
    // Quantized like an aim that came through a command.
    players.aim[p] = angle_from_u16(angle_to_u16(point.rot));
    players.hp[p] = TUNING.hp_max;
    players.flags[p] |= player_flags::ALIVE | player_flags::INVULN;
    players.cooldown[p] = 0;
    players.respawn[p] = 0;
    players.invuln[p] = invuln_ticks;
    players.generation[p] = players.generation[p].wrapping_add(1);
}
