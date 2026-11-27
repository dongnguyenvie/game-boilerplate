//! A synthetic crowd (feature `testkit`) for encoder tests and the 100-player bench (B3, flag
//! F3): avatars and small entities bouncing in a square, deterministic, integer math.

use rb_sim_contract::Kind;

use crate::quant::{QEntity, QuantConfig};

#[derive(Clone, Copy)]
struct Body {
    pos: [i32; 2],
    /// Quantized position units per tick.
    vel: [i32; 2],
}

pub struct Crowd {
    quant: QuantConfig,
    lo: [i32; 2],
    hi: [i32; 2],
    avatars: usize,
    bodies: Vec<Body>,
    frame: Vec<QEntity>,
    tick_hz: i32,
}

impl Crowd {
    /// `avatars` players (ids `0..avatars`) and `others` small entities after them, in a square
    /// of half side `half` world units around the origin.
    pub fn new(avatars: u16, others: u16, half: f32, tick_hz: u16, seed: u64) -> Self {
        let quant = QuantConfig::DEFAULT;
        let lo = [quant.pos(-half, 0) as i32, quant.pos(-half, 1) as i32];
        let hi = [quant.pos(half, 0) as i32, quant.pos(half, 1) as i32];
        let mut rng = seed | 1;
        let mut next = move |n: i32| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n.max(1) as u64) as i32
        };
        let total = usize::from(avatars) + usize::from(others);
        let bodies = (0..total)
            .map(|i| {
                // Avatars walk, the rest fly.
                let speed = if i < usize::from(avatars) { 12 } else { 40 };
                Body {
                    pos: [
                        lo[0] + next(hi[0] - lo[0] + 1),
                        lo[1] + next(hi[1] - lo[1] + 1),
                    ],
                    vel: [next(2 * speed + 1) - speed, next(2 * speed + 1) - speed],
                }
            })
            .collect();
        let mut crowd = Self {
            quant,
            lo,
            hi,
            avatars: usize::from(avatars),
            bodies,
            frame: Vec::with_capacity(total),
            tick_hz: i32::from(tick_hz),
        };
        crowd.fill();
        crowd
    }

    pub fn step(&mut self) {
        for b in &mut self.bodies {
            for a in 0..2 {
                b.pos[a] += b.vel[a];
                if b.pos[a] < self.lo[a] || b.pos[a] > self.hi[a] {
                    b.vel[a] = -b.vel[a];
                    b.pos[a] = b.pos[a].clamp(self.lo[a], self.hi[a]);
                }
            }
        }
        self.fill();
    }

    fn fill(&mut self) {
        self.frame.clear();
        let q = &self.quant;
        for (i, b) in self.bodies.iter().enumerate() {
            let speed = |v: i32| q.vel(v as f32 * self.tick_hz as f32 / q.pos_scale);
            let avatar = i < self.avatars;
            self.frame.push(QEntity {
                id: i as u16,
                generation: 0,
                kind: if avatar {
                    Kind::Player as u8
                } else {
                    Kind::Projectile as u8
                },
                x: b.pos[0] as u32,
                y: b.pos[1] as u32,
                vx: speed(b.vel[0]),
                vy: speed(b.vel[1]),
                rot: 0,
                hp: if avatar { 100 } else { 0 },
                flags: 0,
            });
        }
    }

    /// Every body, ascending id.
    pub fn frame(&self) -> &[QEntity] {
        &self.frame
    }

    /// The view centre of avatar `i`.
    pub fn center(&self, i: usize) -> [u32; 2] {
        self.frame.get(i).map_or([0, 0], |e| [e.x, e.y])
    }
}
