//! Decorations, in separate passes over contiguous slices so LLVM can vectorize them. Rocks and
//! trees never move and are skipped.

use rb_sim_math::{clampf, sin, wrap_angle};

use crate::state::{BOB_AMPLITUDE, BOB_BASE, DECO_MARGIN};
use crate::world::WorldParts;

pub(crate) fn run(w: &mut WorldParts) {
    let dt = w.dt;
    let lim = w.arena.half() - DECO_MARGIN;
    let moving = w.decos.moving();
    let crystals = w.decos.crystals();
    let d = &mut w.decos;
    drift(&mut d.x[moving.clone()], &mut d.vx[moving.clone()], lim, dt);
    drift(&mut d.y[moving.clone()], &mut d.vy[moving.clone()], lim, dt);
    turn(&mut d.rot[moving.clone()], &d.spin[moving], dt);
    bob(
        &mut d.phase[crystals.clone()],
        &d.bob_w[crystals.clone()],
        &mut d.z[crystals],
        dt,
    );
}

/// One axis: integrate, and bounce off the arena edge.
fn drift(pos: &mut [f32], vel: &mut [f32], lim: f32, dt: f32) {
    for (p, v) in pos.iter_mut().zip(vel) {
        let next = *p + *v * dt;
        *v = if next.abs() > lim { -*v } else { *v };
        *p = clampf(next, -lim, lim);
    }
}

fn turn(rot: &mut [f32], spin: &[f32], dt: f32) {
    for (r, s) in rot.iter_mut().zip(spin) {
        *r = wrap_angle(*r + *s * dt);
    }
}

/// The only per-deco transcendental: one `sin` per crystal per tick.
fn bob(phase: &mut [f32], speed: &[f32], z: &mut [f32], dt: f32) {
    for ((ph, w), z) in phase.iter_mut().zip(speed).zip(z) {
        *ph = wrap_angle(*ph + *w * dt);
        *z = BOB_BASE + BOB_AMPLITUDE * sin(*ph);
    }
}
