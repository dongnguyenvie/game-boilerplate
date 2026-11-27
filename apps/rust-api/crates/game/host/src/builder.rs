//! Builds a room on the side runtime (D1: room memory is allocated and freed off the shards).

use std::sync::Arc;

use rb_game_room::{ModeSpec, Room, RoomConfig, RoomDefaults};
use rb_game_shard::TickClock;
use rb_sim_netcode::TickTimeline;

use crate::ports::MatchSpec;

pub(crate) fn build_room(
    spec: &MatchSpec,
    mode: &'static ModeSpec,
    defaults: &RoomDefaults,
    clock: TickClock,
) -> Result<(Box<Room>, Arc<TickTimeline>), String> {
    let mut roster = [None; 8];
    for &(slot, user) in &spec.roster {
        if usize::from(slot) < roster.len() && slot < mode.slots {
            roster[usize::from(slot)] = Some(user);
        }
    }
    let cfg =
        RoomConfig::new(spec.match_id, mode, spec.seed, roster, defaults).with_bots(spec.bots);
    let hz = mode.world.tick_hz as u16;
    let timeline = Arc::new(TickTimeline::new(clock.now_us(), hz));
    let room = Room::new(cfg, timeline.clone()).map_err(|e| format!("{e:?}"))?;
    Ok((Box::new(room), timeline))
}
