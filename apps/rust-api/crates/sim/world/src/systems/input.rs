//! Command validation and latching, including `Join` and `Leave`.

use rb_sim_contract::{Command, CommandKind, SpawnPoint, player_flags};
use rb_sim_math::{angle_to_u16, dist2};

use crate::arena::SPAWN_COUNT;
use crate::config::TUNING;
use crate::state::{NO_TARGET, PLAYERS};
use crate::systems::respawn;
use crate::world::WorldParts;

pub(crate) fn apply(w: &mut WorldParts, cmd: &Command) {
    let p = usize::from(cmd.player());
    if p >= PLAYERS {
        return reject(w);
    }
    let connected = w.players.is_connected(p);
    match cmd.kind() {
        Some(CommandKind::Input) if connected => w.players.input[p] = *cmd,
        Some(CommandKind::Join) if !connected => {
            let point = free_spawn(w);
            connect(w, p, cmd.buttons & 1 != 0, point);
        }
        Some(CommandKind::Leave) if connected => disconnect(w, p),
        _ => reject(w),
    }
}

fn reject(w: &mut WorldParts) {
    w.cmds_rejected = w.cmds_rejected.wrapping_add(1);
}

/// Connects player `p` and spawns it at `point`. Kills and deaths stay from an earlier stay.
pub(crate) fn connect(w: &mut WorldParts, p: usize, bot: bool, point: SpawnPoint) {
    let players = &mut w.players;
    players.flags[p] = player_flags::CONNECTED | if bot { player_flags::BOT } else { 0 };
    // Idle and facing the way of the spawn point until the first Input.
    players.input[p] = Command::input(p as u8, 0, 0, 0, angle_to_u16(point.rot));
    players.bot_timer[p] = 0;
    players.bot_target[p] = NO_TARGET;
    players.bot_wx[p] = point.x;
    players.bot_wy[p] = point.y;
    respawn::spawn(players, p, point, w.ticks.invuln);
    players.joined |= 1 << p;
}

/// The slot is hidden from the next snapshot on.
fn disconnect(w: &mut WorldParts, p: usize) {
    let players = &mut w.players;
    players.flags[p] &= !(player_flags::CONNECTED | player_flags::ALIVE | player_flags::INVULN);
    players.vx[p] = 0.0;
    players.vy[p] = 0.0;
    players.teleport &= !(1 << p);
    players.joined &= !(1 << p);
}

/// A random spawn point with no living player on it; any spawn point when all are taken.
fn free_spawn(w: &mut WorldParts) -> SpawnPoint {
    let clearance = 4.0 * TUNING.player_radius;
    let mut free = [0usize; SPAWN_COUNT];
    let mut count = 0;
    for (i, point) in w.arena.spawns().iter().enumerate() {
        let taken = (0..PLAYERS).any(|p| {
            w.players.is_alive(p)
                && dist2(point.x, point.y, w.players.x[p], w.players.y[p]) < clearance * clearance
        });
        if !taken {
            free[count] = i;
            count += 1;
        }
    }
    let pick = if count > 0 {
        free[w.rng_respawn.below(count as u32) as usize]
    } else {
        w.rng_respawn.below(SPAWN_COUNT as u32) as usize
    };
    w.arena.spawns()[pick]
}
