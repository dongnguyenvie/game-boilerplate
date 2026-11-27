//! Open rooms (`docs/specs/open-room.md`): the seats of each open room on this node go to the
//! directory, so the API hands out only free slots. One writer task, so writes never overtake
//! each other: it writes a room when it changes and every room each heartbeat period (the entry
//! lives `SERVER_TTL_S`, so a dead node's rooms leave the directory on their own).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rb_game_ticket::directory::{HEARTBEAT_S, SERVER_TTL_S};
use rb_sim_netcode::MatchId;
use tokio::sync::mpsc;

use crate::ports::OpenRoom;
use crate::state::HostState;

pub(crate) struct OpenRooms {
    rooms: Mutex<HashMap<MatchId, OpenRoom>>,
    changed: mpsc::UnboundedSender<MatchId>,
}

impl OpenRooms {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<MatchId>) {
        let (changed, rx) = mpsc::unbounded_channel();
        let rooms = Mutex::new(HashMap::new());
        (Self { rooms, changed }, rx)
    }

    fn with<R>(&self, f: impl FnOnce(&mut HashMap<MatchId, OpenRoom>) -> R) -> R {
        f(&mut self.rooms.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// `RoomEffect::Seats`: only open rooms send it, so this is where a room enters the map.
    pub fn seats(&self, id: MatchId, seats: u8) {
        self.with(|m| m.entry(id).or_default().seats = seats);
        let _ = self.changed.send(id);
    }

    /// The match ended: the API gives out no more slots in it.
    pub fn ended(&self, id: MatchId) {
        if self.with(|m| m.get_mut(&id).map(|r| r.ended = true).is_some()) {
            let _ = self.changed.send(id);
        }
    }

    pub fn closed(&self, id: MatchId) {
        if self.with(|m| m.remove(&id).is_some()) {
            let _ = self.changed.send(id);
        }
    }

    fn get(&self, id: &MatchId) -> Option<OpenRoom> {
        self.with(|m| m.get(id).copied())
    }

    fn ids(&self) -> Vec<MatchId> {
        self.with(|m| m.keys().copied().collect())
    }
}

async fn write(h: &HostState, id: MatchId) {
    let room = h.open_rooms.get(&id).map(|r| OpenRoom {
        unix_ms: (h.providers.unix_ms)(),
        ..r
    });
    let ttl = Duration::from_secs(SERVER_TTL_S);
    if let Err(e) = h
        .providers
        .directory
        .open_room(&id, room.as_ref(), ttl)
        .await
    {
        tracing::warn!(error = %e, match_id = ?id.0, "open room seats not published");
    }
}

pub(crate) async fn run(
    h: Arc<HostState>,
    mut changed: mpsc::UnboundedReceiver<MatchId>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut every = tokio::time::interval(Duration::from_secs(HEARTBEAT_S));
    loop {
        tokio::select! {
            id = changed.recv() => match id {
                Some(id) => write(&h, id).await,
                None => return,
            },
            _ = every.tick() => {
                for id in h.open_rooms.ids() {
                    write(&h, id).await;
                }
            }
            _ = stop.changed() => if *stop.borrow() { return },
        }
    }
}
