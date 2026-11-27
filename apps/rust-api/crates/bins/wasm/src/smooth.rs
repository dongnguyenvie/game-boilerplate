//! Remote-avatar correction smoothing (server spec §5.10.2, chunk C14). Render only: the predicted
//! world is never touched. When a rollback moves a remote avatar, it stays drawn where it was and
//! the offset decays over ~100 ms. Respawns, teleports and large corrections snap.

use rb_sim_contract::{Layout, MAX_PLAYERS, Pose};
use rb_sim_world::World;

const PLAYERS: usize = MAX_PLAYERS as usize;
const POSE: usize = Pose::WORDS as usize;
/// Exponential decay time constant: about 5 % of the offset is left after 100 ms.
const TAU_MS: f64 = 33.0;
/// Corrections farther than this (world units) snap.
const SNAP_DIST: f32 = 4.0;
/// Offsets below this are dropped.
const EPS: f32 = 1e-3;

#[derive(Default)]
pub struct Smoother {
    dx: [f32; PLAYERS],
    dy: [f32; PLAYERS],
    /// Drawn position before the message (prediction + offset).
    bx: [f32; PLAYERS],
    by: [f32; PLAYERS],
    generation: [u16; PLAYERS],
    last_ms: f64,
}

impl Smoother {
    /// Before a message that may roll back: remember where each avatar is drawn.
    pub fn before(&mut self, w: &World) {
        let pl = w.players();
        for p in 0..PLAYERS {
            self.bx[p] = pl.x[p] + self.dx[p];
            self.by[p] = pl.y[p] + self.dy[p];
            self.generation[p] = pl.generation[p];
        }
    }

    /// After a rollback: the correction of every remote avatar becomes its offset.
    pub fn after_rollback(&mut self, w: &World, own: usize) {
        let pl = w.players();
        for p in 0..PLAYERS {
            let jumped = pl.generation[p] != self.generation[p] || pl.teleport & (1 << p) != 0;
            let ex = self.bx[p] - pl.x[p];
            let ey = self.by[p] - pl.y[p];
            if p == own || jumped || !pl.is_alive(p) || ex * ex + ey * ey > SNAP_DIST * SNAP_DIST {
                self.dx[p] = 0.0;
                self.dy[p] = 0.0;
            } else {
                self.dx[p] = ex;
                self.dy[p] = ey;
            }
        }
    }

    /// Decays the offsets to `now_ms`.
    pub fn decay(&mut self, now_ms: f64) {
        let dt = (now_ms - self.last_ms).max(0.0);
        self.last_ms = now_ms;
        let k = (-dt / TAU_MS).exp() as f32;
        for p in 0..PLAYERS {
            self.dx[p] *= k;
            self.dy[p] *= k;
            if self.dx[p].abs() < EPS && self.dy[p].abs() < EPS {
                self.dx[p] = 0.0;
                self.dy[p] = 0.0;
            }
        }
    }

    /// Adds the offsets to the player poses of a written slot image (pose block at word `pose_at`).
    pub fn apply(&self, w: &World, snap: &mut [u32], pose_at: usize) {
        let pl = w.players();
        for p in 0..PLAYERS {
            if self.dx[p] == 0.0 && self.dy[p] == 0.0 {
                continue;
            }
            let at = pose_at + p * POSE;
            snap[at] = (pl.x[p] + self.dx[p]).to_bits();
            snap[at + 1] = (pl.y[p] + self.dy[p]).to_bits();
        }
    }

    pub fn clear(&mut self) {
        self.dx = [0.0; PLAYERS];
        self.dy = [0.0; PLAYERS];
    }
}
