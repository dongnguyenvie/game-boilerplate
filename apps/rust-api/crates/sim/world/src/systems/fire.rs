//! Shooting: cooldowns, and a projectile from a free slot.

use rb_sim_contract::{EventKind, buttons};
use rb_sim_math::sin_cos;

use crate::config::TUNING;
use crate::state::PLAYERS;
use crate::world::WorldParts;

/// Gap between the player's edge and a new projectile.
const MUZZLE_GAP: f32 = 0.2;

pub(crate) fn run(w: &mut WorldParts) {
    let tick = w.event_tick();
    for p in 0..PLAYERS {
        w.players.cooldown[p] = w.players.cooldown[p].saturating_sub(1);
        if !w.players.is_alive(p)
            || w.players.cooldown[p] != 0
            || w.players.input[p].buttons & buttons::FIRE == 0
        {
            continue;
        }
        let Some(i) = w.projectiles.alloc() else {
            w.shots_dropped = w.shots_dropped.wrapping_add(1);
            continue;
        };
        let (s, c) = sin_cos(w.players.aim[p]);
        let muzzle = TUNING.player_radius + MUZZLE_GAP;
        let (x, y) = (w.players.x[p], w.players.y[p]);
        let shots = &mut w.projectiles;
        shots.x[i] = x + c * muzzle;
        shots.y[i] = y + s * muzzle;
        shots.vx[i] = c * TUNING.projectile_speed;
        shots.vy[i] = s * TUNING.projectile_speed;
        shots.life[i] = w.ticks.projectile_life;
        shots.owner[i] = p as u8;
        w.players.cooldown[p] = w.ticks.fire_interval;
        w.events.push(EventKind::Fire, tick, (x, y), p as u32, 0);
    }
}
