//! The static region image: arena, walls, spawn points and the instance slot ranges.

use rb_sim_contract::{
    Kind, Layout, MAX_PLAYERS, RangeDesc, STATIC_RANGE_CAP, STATIC_SPAWN_CAP, STATIC_WALL_CAP,
    SpawnPoint, StaticHeader, Wall,
};
use rb_sim_world::World;

/// Word index of a field of a contract struct.
macro_rules! word {
    ($t:ty, $f:ident) => {
        ::core::mem::offset_of!($t, $f) / 4
    };
}
pub(crate) use word;

const WALL_AT: u32 = StaticHeader::SIZE;
const SPAWN_AT: u32 = WALL_AT + STATIC_WALL_CAP * Wall::SIZE;
const RANGE_AT: u32 = SPAWN_AT + STATIC_SPAWN_CAP * SpawnPoint::SIZE;
/// Bytes of the static region; fixed, so it never needs to grow.
pub const STATIC_BYTES: u32 = RANGE_AT + STATIC_RANGE_CAP * RangeDesc::SIZE;

/// The slot of the first deco: players, then projectiles, then decos.
pub fn deco_base(world: &World) -> u32 {
    MAX_PLAYERS + world.projectiles().cap
}

/// Fills `out` (`STATIC_BYTES / 4` words).
pub fn write_static(world: &World, version: u32, out: &mut [u32]) {
    out.fill(0);
    let arena = world.arena();
    let walls = arena.walls();
    let spawns = arena.spawns();
    let wall_count = walls.len().min(STATIC_WALL_CAP as usize);
    let spawn_count = spawns.len().min(STATIC_SPAWN_CAP as usize);

    for (i, w) in walls.iter().take(wall_count).enumerate() {
        let at = (WALL_AT / 4) as usize + i * Wall::WORDS as usize;
        out[at + word!(Wall, min_x)] = w.min_x.to_bits();
        out[at + word!(Wall, min_y)] = w.min_y.to_bits();
        out[at + word!(Wall, max_x)] = w.max_x.to_bits();
        out[at + word!(Wall, max_y)] = w.max_y.to_bits();
    }
    for (i, s) in spawns.iter().take(spawn_count).enumerate() {
        let at = (SPAWN_AT / 4) as usize + i * SpawnPoint::WORDS as usize;
        out[at + word!(SpawnPoint, x)] = s.x.to_bits();
        out[at + word!(SpawnPoint, y)] = s.y.to_bits();
        out[at + word!(SpawnPoint, rot)] = s.rot.to_bits();
    }

    let mut ranges = 0usize;
    let mut range = |kind: u32, start: u32, count: u32| {
        if count == 0 || ranges >= STATIC_RANGE_CAP as usize {
            return;
        }
        let at = (RANGE_AT / 4) as usize + ranges * RangeDesc::WORDS as usize;
        out[at + word!(RangeDesc, kind)] = kind;
        out[at + word!(RangeDesc, start)] = start;
        out[at + word!(RangeDesc, count)] = count;
        ranges += 1;
    };
    range(Kind::Player as u32, 0, MAX_PLAYERS);
    range(
        Kind::Projectile as u32,
        MAX_PLAYERS,
        world.projectiles().cap,
    );
    let base = deco_base(world);
    for r in &world.decos().ranges {
        range(r.kind, base + r.start, r.count);
    }

    out[word!(StaticHeader, version)] = version;
    out[word!(StaticHeader, arena_half)] = arena.half().to_bits();
    out[word!(StaticHeader, wall_count)] = wall_count as u32;
    out[word!(StaticHeader, spawn_count)] = spawn_count as u32;
    out[word!(StaticHeader, range_count)] = ranges as u32;
    out[word!(StaticHeader, wall_offset)] = WALL_AT;
    out[word!(StaticHeader, spawn_offset)] = SPAWN_AT;
    out[word!(StaticHeader, range_offset)] = RANGE_AT;
}
