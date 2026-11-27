//! Projectiles fly straight until their life ends or they leave the open arena.

use crate::world::WorldParts;

pub(crate) fn run(w: &mut WorldParts) {
    let half = w.arena.half();
    for i in 0..w.projectiles.cap as usize {
        let shots = &mut w.projectiles;
        if shots.life[i] == 0 {
            continue;
        }
        shots.x[i] += shots.vx[i] * w.dt;
        shots.y[i] += shots.vy[i] * w.dt;
        shots.life[i] -= 1;
        let (x, y) = (shots.x[i], shots.y[i]);
        if shots.life[i] == 0 || x.abs() > half || y.abs() > half || w.arena.in_pillar(x, y, 0.0) {
            shots.release(i);
        }
    }
}
