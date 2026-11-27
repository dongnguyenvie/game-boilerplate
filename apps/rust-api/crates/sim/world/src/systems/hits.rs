//! Projectile against player, damage, kills and score.

use rb_sim_contract::{EventKind, player_flags};
use rb_sim_math::dist2;

use crate::config::TUNING;
use crate::state::PLAYERS;
use crate::world::WorldParts;

/// Projectiles in ascending slot order, players in ascending index order; a projectile hits once.
pub(crate) fn run(w: &mut WorldParts) {
    let tick = w.event_tick();
    let reach = TUNING.player_radius + TUNING.projectile_radius;
    for i in 0..w.projectiles.cap as usize {
        if w.projectiles.life[i] == 0 {
            continue;
        }
        let (x, y) = (w.projectiles.x[i], w.projectiles.y[i]);
        let owner = usize::from(w.projectiles.owner[i]);
        for p in 0..PLAYERS {
            let players = &mut w.players;
            if p == owner
                || !players.is_alive(p)
                || players.invuln[p] != 0
                || dist2(x, y, players.x[p], players.y[p]) >= reach * reach
            {
                continue;
            }
            players.hp[p] = players.hp[p].saturating_sub(TUNING.damage);
            w.events
                .push(EventKind::Hit, tick, (x, y), owner as u32, p as u32);
            w.projectiles.release(i);
            if players.hp[p] == 0 {
                players.flags[p] &= !player_flags::ALIVE;
                players.vx[p] = 0.0;
                players.vy[p] = 0.0;
                players.deaths[p] = players.deaths[p].wrapping_add(1);
                players.kills[owner] = players.kills[owner].wrapping_add(1);
                players.respawn[p] = w.ticks.respawn;
                let at = (players.x[p], players.y[p]);
                w.events
                    .push(EventKind::Kill, tick, at, owner as u32, p as u32);
            }
            break;
        }
    }
}
