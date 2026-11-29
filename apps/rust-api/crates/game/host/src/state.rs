use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crossbeam_channel::Sender;
use rb_game_room::{ModeSpec, RoomDefaults};
use rb_game_shard::{ShardCtl, TickClock};

use crate::drain::Draining;
use crate::metrics::HostMetrics;
use crate::open_rooms::OpenRooms;
use crate::ports::Providers;
use crate::router::RoomRouter;

pub(crate) struct ShardRef {
    pub ctl: Sender<ShardCtl>,
    pub rooms: Arc<AtomicU32>,
    pub max_rooms: u32,
}

/// Shared by admission, the effects dispatcher, the heartbeat and admin.
pub(crate) struct HostState {
    pub server_id: String,
    pub region: String,
    pub public_url: String,
    pub modes: &'static [ModeSpec],
    pub room_defaults: RoomDefaults,
    pub providers: Providers,
    pub router: RoomRouter,
    pub shards: Vec<ShardRef>,
    pub draining: Draining,
    pub next_session: AtomicU64,
    pub metrics: HostMetrics,
    pub clock: TickClock,
    pub side: tokio::runtime::Handle,
    /// The last heartbeat reached the directory.
    pub directory_ok: std::sync::atomic::AtomicBool,
    /// The seats of this node's open rooms, published in the directory.
    pub open_rooms: OpenRooms,
    /// The agent debug routes' log source; `None` unless the binary was built for it.
    pub debug: Option<Arc<dyn crate::admin::DebugLogs>>,
    /// The rooms' desync dumps (`RoomDefaults::keep_states`).
    pub desyncs: crate::desyncs::Desyncs,
}

impl HostState {
    /// The shard with the fewest rooms that still has room.
    pub fn pick_shard(&self) -> Option<(u16, Sender<ShardCtl>)> {
        self.shards
            .iter()
            .enumerate()
            .filter(|(_, s)| s.rooms.load(Ordering::Relaxed) < s.max_rooms)
            .min_by_key(|(_, s)| s.rooms.load(Ordering::Relaxed))
            .map(|(i, s)| (i as u16, s.ctl.clone()))
    }

    pub fn shard_ctl(&self, shard: u16) -> Option<&Sender<ShardCtl>> {
        self.shards.get(usize::from(shard)).map(|s| &s.ctl)
    }

    pub fn rooms(&self) -> u32 {
        self.shards
            .iter()
            .map(|s| s.rooms.load(Ordering::Relaxed))
            .sum()
    }

    pub fn capacity(&self) -> u32 {
        self.shards.iter().map(|s| s.max_rooms).sum()
    }
}
