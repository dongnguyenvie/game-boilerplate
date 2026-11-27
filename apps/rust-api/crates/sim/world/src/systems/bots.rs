//! Bots write an `Input` command into the same latch humans use.

use rb_sim_contract::{Command, buttons, player_flags};
use rb_sim_math::{TAU, angle_to_u16, atan2, dist2, normalize_or_zero};

use crate::config::TUNING;
use crate::state::{NO_TARGET, PLAYERS, Players};
use crate::world::WorldParts;

/// Wander points keep this far from the arena edge.
const WANDER_BORDER: f32 = 2.0;
/// A bot this close to its wander point stands still.
const ARRIVE_DIST: f32 = 1.0;
const MOVE_SCALE: f32 = 32767.0;

pub(crate) fn run(w: &mut WorldParts) {
    let retarget = w.tick.is_multiple_of(w.ticks.bot_retarget);
    let lim = w.arena.half() - WANDER_BORDER;
    for p in 0..PLAYERS {
        if !w
            .players
            .has(p, player_flags::CONNECTED | player_flags::BOT)
        {
            continue;
        }
        if retarget {
            w.players.bot_target[p] = nearest_enemy(&w.players, p);
        }
        if w.players.bot_timer[p] == 0 {
            w.players.bot_wx[p] = w.rng_bots.range_f32(-lim, lim);
            w.players.bot_wy[p] = w.rng_bots.range_f32(-lim, lim);
            let span = w.ticks.bot_wander_max - w.ticks.bot_wander_min + 1;
            w.players.bot_timer[p] = w.ticks.bot_wander_min + w.rng_bots.below(span);
        } else {
            w.players.bot_timer[p] -= 1;
        }

        let (x, y) = (w.players.x[p], w.players.y[p]);
        let (wx, wy) = (w.players.bot_wx[p], w.players.bot_wy[p]);
        let (mx, my) = if dist2(x, y, wx, wy) > ARRIVE_DIST * ARRIVE_DIST {
            normalize_or_zero(wx - x, wy - y)
        } else {
            (0.0, 0.0)
        };

        let target = usize::from(w.players.bot_target[p]);
        let mut fire = 0;
        let aim = if target < PLAYERS && w.players.is_alive(target) {
            let (tx, ty) = (w.players.x[target], w.players.y[target]);
            if dist2(x, y, tx, ty) <= TUNING.bot_fire_range * TUNING.bot_fire_range {
                fire = buttons::FIRE;
            }
            let error = w
                .rng_bots
                .range_f32(-TUNING.bot_aim_error, TUNING.bot_aim_error);
            atan2(ty - y, tx - x) + error
        } else if mx != 0.0 || my != 0.0 {
            atan2(my, mx)
        } else {
            // Keep the current heading.
            w.players.aim[p] % TAU
        };

        w.players.input[p] = Command::input(
            p as u8,
            fire,
            (mx * MOVE_SCALE) as i16,
            (my * MOVE_SCALE) as i16,
            angle_to_u16(aim),
        );
    }
}

/// The closest other living player; a tie goes to the lower index.
fn nearest_enemy(players: &Players, p: usize) -> u8 {
    let mut best = NO_TARGET;
    let mut best_d2 = f32::INFINITY;
    for q in 0..PLAYERS {
        if q == p || !players.is_alive(q) {
            continue;
        }
        let d2 = dist2(players.x[p], players.y[p], players.x[q], players.y[q]);
        if d2 < best_d2 {
            best = q as u8;
            best_d2 = d2;
        }
    }
    best
}
