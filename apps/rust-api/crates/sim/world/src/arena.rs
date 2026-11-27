//! The arena: walls and spawn points. The same data feeds the static channel.

use rb_sim_contract::{SpawnPoint, Wall};
use rb_sim_math::{PI, TAU, sin_cos, wrap_angle};

/// Half the side of the square arena; 1 unit is 1 m.
pub const ARENA_HALF: f32 = 50.0;
/// 4 outer walls, then the pillars.
pub const WALL_COUNT: usize = 8;
pub const PILLAR_COUNT: usize = 4;
pub const SPAWN_COUNT: usize = 8;

const OUTER_COUNT: usize = WALL_COUNT - PILLAR_COUNT;
const WALL_THICKNESS: f32 = 1.0;
const PILLAR_HALF: f32 = 2.0;
const PILLAR_OFFSET: f32 = 20.0;
const SPAWN_RADIUS: f32 = 35.0;

#[derive(Clone, Debug)]
pub struct ArenaMap {
    half: f32,
    walls: [Wall; WALL_COUNT],
    spawns: [SpawnPoint; SPAWN_COUNT],
}

const fn wall(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Wall {
    Wall {
        min_x,
        min_y,
        max_x,
        max_y,
    }
}

const fn pillar(x: f32, y: f32) -> Wall {
    wall(
        x - PILLAR_HALF,
        y - PILLAR_HALF,
        x + PILLAR_HALF,
        y + PILLAR_HALF,
    )
}

impl ArenaMap {
    pub(crate) fn new(half: f32) -> Self {
        let out = half + WALL_THICKNESS;
        let walls = [
            wall(-out, -out, -half, out),
            wall(half, -out, out, out),
            wall(-half, -out, half, -half),
            wall(-half, half, half, out),
            pillar(-PILLAR_OFFSET, -PILLAR_OFFSET),
            pillar(PILLAR_OFFSET, -PILLAR_OFFSET),
            pillar(-PILLAR_OFFSET, PILLAR_OFFSET),
            pillar(PILLAR_OFFSET, PILLAR_OFFSET),
        ];
        let mut spawns = [SpawnPoint::default(); SPAWN_COUNT];
        for (i, spawn) in spawns.iter_mut().enumerate() {
            let angle = i as f32 * (TAU / SPAWN_COUNT as f32);
            let (s, c) = sin_cos(angle);
            *spawn = SpawnPoint {
                x: c * SPAWN_RADIUS,
                y: s * SPAWN_RADIUS,
                // Facing the center.
                rot: wrap_angle(angle + PI),
                reserved: 0,
            };
        }
        Self {
            half,
            walls,
            spawns,
        }
    }

    pub fn half(&self) -> f32 {
        self.half
    }

    pub fn walls(&self) -> &[Wall] {
        &self.walls
    }

    /// The walls inside the arena.
    pub fn pillars(&self) -> &[Wall] {
        &self.walls[OUTER_COUNT..]
    }

    pub fn spawns(&self) -> &[SpawnPoint] {
        &self.spawns
    }

    /// Whether `(x, y)` is inside a pillar grown by `margin`.
    pub(crate) fn in_pillar(&self, x: f32, y: f32, margin: f32) -> bool {
        self.pillars().iter().any(|w| {
            x > w.min_x - margin
                && x < w.max_x + margin
                && y > w.min_y - margin
                && y < w.max_y + margin
        })
    }
}
