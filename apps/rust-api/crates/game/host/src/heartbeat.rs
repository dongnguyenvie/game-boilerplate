use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rb_game_ticket::directory::{HEARTBEAT_S, SERVER_TTL_S};
use rb_sim_netcode::NET_PROTO_VERSION;

use crate::ports::ServerStatus;
use crate::state::HostState;

pub(crate) fn status(h: &HostState) -> ServerStatus {
    ServerStatus {
        server_id: h.server_id.clone(),
        region: h.region.clone(),
        public_url: h.public_url.clone(),
        proto: NET_PROTO_VERSION,
        rooms: h.rooms(),
        capacity: h.capacity(),
        players: h.metrics.players(),
        draining: h.draining.get(),
        unix_ms: (h.providers.unix_ms)(),
    }
}

pub(crate) async fn beat_once(h: &HostState) {
    let s = status(h);
    match h
        .providers
        .directory
        .heartbeat(&s, Duration::from_secs(SERVER_TTL_S))
        .await
    {
        Ok(()) => h.directory_ok.store(true, Ordering::Relaxed),
        Err(e) => {
            h.directory_ok.store(false, Ordering::Relaxed);
            tracing::warn!(error = %e, "heartbeat failed");
        }
    }
}

/// `ServerStatus` every 2 s, TTL 6 s.
pub(crate) async fn run(h: Arc<HostState>, mut stop: tokio::sync::watch::Receiver<bool>) {
    let mut every = tokio::time::interval(Duration::from_secs(HEARTBEAT_S));
    loop {
        tokio::select! {
            _ = every.tick() => beat_once(&h).await,
            _ = stop.changed() => if *stop.borrow() { return },
        }
    }
}
