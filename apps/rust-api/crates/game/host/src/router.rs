//! match → shard. One room creation per match: a `OnceCell` per match id, the map lock is held
//! only to clone the `Arc` (never across `.await`, never touched by a shard).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rb_sim_netcode::{MatchId, TickTimeline};
use tokio::sync::OnceCell;

/// How long an ended match answers `MatchEnded` to late joins.
const TOMBSTONE: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Route {
    pub shard: u16,
    pub timeline: Arc<TickTimeline>,
}

#[derive(Default)]
pub struct RoomRouter {
    live: Mutex<HashMap<MatchId, Arc<OnceCell<Route>>>>,
    ended: Mutex<HashMap<MatchId, Instant>>,
}

pub enum Lookup {
    Cell(Arc<OnceCell<Route>>),
    Ended,
}

impl RoomRouter {
    pub fn lookup(&self, id: MatchId) -> Lookup {
        {
            let mut ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(&at) = ended.get(&id) {
                if at.elapsed() < TOMBSTONE {
                    return Lookup::Ended;
                }
                ended.remove(&id);
            }
        }
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        Lookup::Cell(live.entry(id).or_default().clone())
    }

    /// The match runs here now (initialized cell).
    pub fn is_live(&self, id: MatchId) -> bool {
        let live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        live.get(&id).is_some_and(|c| c.initialized())
    }

    /// The matches with a room here, and their shard (agent debug `/debug/rooms`).
    pub fn live(&self) -> Vec<(MatchId, u16)> {
        let live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<_> = live
            .iter()
            .filter_map(|(id, c)| c.get().map(|r| (*id, r.shard)))
            .collect();
        out.sort_unstable();
        out
    }

    /// A failed creation leaves an empty cell: drop it so the map does not grow.
    pub fn forget_uninit(&self, id: MatchId) {
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        if live.get(&id).is_some_and(|c| !c.initialized()) {
            live.remove(&id);
        }
    }

    /// `RoomClosed`/`RoomFailed`: the match leaves the map and becomes a tombstone.
    pub fn closed(&self, id: MatchId) {
        self.live
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        let mut ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        ended.retain(|_, at| at.elapsed() < TOMBSTONE);
        ended.insert(id, Instant::now());
    }
}
