//! Living players move by their latched command and are pushed out of walls.

use rb_sim_contract::Wall;
use rb_sim_math::{angle_from_u16, clampf, len2, normalize_or_zero, sqrt};

use crate::config::TUNING;
use crate::state::PLAYERS;
use crate::world::WorldParts;

const INV_MOVE_SCALE: f32 = 1.0 / 32767.0;

pub(crate) fn run(w: &mut WorldParts) {
    let radius = TUNING.player_radius;
    let lim = w.arena.half() - radius;
    for p in 0..PLAYERS {
        if !w.players.is_alive(p) {
            continue;
        }
        let cmd = w.players.input[p];
        let (qx, qy) = cmd.move_q();
        let mut mx = f32::from(qx) * INV_MOVE_SCALE;
        let mut my = f32::from(qy) * INV_MOVE_SCALE;
        if len2(mx, my) > 1.0 {
            (mx, my) = normalize_or_zero(mx, my);
        }
        let vx = mx * TUNING.player_speed;
        let vy = my * TUNING.player_speed;
        let mut x = w.players.x[p] + vx * w.dt;
        let mut y = w.players.y[p] + vy * w.dt;
        for wall in w.arena.walls() {
            (x, y) = push_out(x, y, radius, wall);
        }
        w.players.x[p] = clampf(x, -lim, lim);
        w.players.y[p] = clampf(y, -lim, lim);
        w.players.vx[p] = vx;
        w.players.vy[p] = vy;
        w.players.aim[p] = angle_from_u16(cmd.aim_q());
    }
}

/// Moves a circle out of a wall: along the contact normal, or, with its center inside the box, out
/// of the closest face (ties: -x, +x, -y, +y).
fn push_out(x: f32, y: f32, r: f32, wall: &Wall) -> (f32, f32) {
    let dx = x - clampf(x, wall.min_x, wall.max_x);
    let dy = y - clampf(y, wall.min_y, wall.max_y);
    let d2 = len2(dx, dy);
    if d2 >= r * r {
        return (x, y);
    }
    if d2 > 0.0 {
        let d = sqrt(d2);
        let push = (r - d) / d;
        return (x + dx * push, y + dy * push);
    }
    let left = x - wall.min_x;
    let right = wall.max_x - x;
    let down = y - wall.min_y;
    let up = wall.max_y - y;
    let min = left.min(right).min(down).min(up);
    if min == left {
        (wall.min_x - r, y)
    } else if min == right {
        (wall.max_x + r, y)
    } else if min == down {
        (x, wall.min_y - r)
    } else {
        (x, wall.max_y + r)
    }
}
