//! `HostAdmission` (§5.6 steps 1–6), on the io runtime.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use rb_game_net::{Admission, Admitted, CloseReason, INPUT_RING, OUTBOX_DEPTH};
use rb_game_room::JoinRequest;
use rb_game_shard::ShardCtl;
use rb_sim_netcode::{
    Hello, MatchId, NET_PROTO_VERSION, Reject, RejectCode, SessionId, decode_control,
    net_fingerprint,
};

use crate::builder::build_room;
use crate::router::{Lookup, Route};
use crate::state::HostState;

pub struct HostAdmission {
    pub(crate) host: Arc<HostState>,
    sessions: Mutex<HashMap<SessionId, (MatchId, u8, u16)>>,
}

fn reject(code: RejectCode) -> Reject {
    let retry_after_ms = match code {
        RejectCode::Busy => 1000,
        RejectCode::Draining => 2000,
        _ => 0,
    };
    Reject {
        code,
        retry_after_ms,
    }
}

impl HostAdmission {
    pub(crate) fn new(host: Arc<HostState>) -> Self {
        Self {
            host,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    async fn route(&self, id: MatchId) -> Result<Route, RejectCode> {
        let h = &self.host;
        let cell = match h.router.lookup(id) {
            Lookup::Ended => return Err(RejectCode::MatchEnded),
            Lookup::Cell(c) => c,
        };
        if let Some(r) = cell.get() {
            return Ok(r.clone());
        }
        let r = cell.get_or_try_init(|| self.create(id)).await.cloned();
        if r.is_err() {
            h.router.forget_uninit(id);
        }
        r
    }

    /// First join of a match on this node: directory lookup, room build on the side runtime,
    /// adoption by the least loaded shard.
    async fn create(&self, id: MatchId) -> Result<Route, RejectCode> {
        let h = self.host.clone();
        if h.draining.get() {
            return Err(RejectCode::Draining);
        }
        let spec = match h.providers.directory.match_spec(&id).await {
            Ok(Some(s)) => s,
            Ok(None) => return Err(RejectCode::MatchNotFound),
            Err(e) => {
                tracing::warn!(error = %e, "directory lookup failed");
                return Err(RejectCode::Internal);
            }
        };
        if spec.server_id != h.server_id {
            return Err(RejectCode::WrongServer);
        }
        let Some(mode) = h.modes.iter().find(|m| m.id == spec.mode) else {
            tracing::warn!(mode = spec.mode, "unknown game mode");
            return Err(RejectCode::Internal);
        };
        let (shard, ctl) = h.pick_shard().ok_or(RejectCode::Busy)?;
        let defaults = h.room_defaults;
        let clock = h.clock;
        let built = h
            .side
            .spawn(async move { build_room(&spec, mode, &defaults, clock) })
            .await
            .map_err(|_| RejectCode::Internal)?;
        let (room, timeline) = built.map_err(|e| {
            tracing::error!(error = %e, "room build failed");
            RejectCode::Internal
        })?;
        if let Err(e) = ctl.try_send(ShardCtl::Adopt(room)) {
            // Free the room on the side runtime, not here.
            let back = e.into_inner();
            h.side.spawn(async move { drop(back) });
            return Err(RejectCode::Busy);
        }
        Ok(Route { shard, timeline })
    }

    async fn admit_inner(&self, hello: &[u8]) -> Result<Admitted, RejectCode> {
        let h = &self.host;
        let started = Instant::now();
        let hello = decode_control::<Hello<'_>>(hello).map_err(|_| RejectCode::ProtoMismatch)?;
        if hello.proto != NET_PROTO_VERSION {
            return Err(RejectCode::ProtoMismatch);
        }
        if hello.fingerprint != net_fingerprint() {
            return Err(RejectCode::FingerprintMismatch);
        }
        let claims = h
            .providers
            .verifier
            .verify(hello.ticket, (h.providers.unix_ms)())?;
        let id = MatchId(claims.match_id);
        if h.draining.get() && !h.router.is_live(id) {
            return Err(RejectCode::Draining);
        }
        let routing = Instant::now();
        let route = self.route(id).await?;
        // The directory lookup and room build, for the first join of a match.
        let route_us = routing.elapsed().as_micros() as u64;
        let (producer, consumer) = rtrb::RingBuffer::new(INPUT_RING);
        let (tx, rx) = tokio::sync::mpsc::channel(OUTBOX_DEPTH);
        let session = SessionId(h.next_session.fetch_add(1, Ordering::Relaxed));
        let req = JoinRequest {
            slot: claims.slot,
            session,
            user_id: claims.user_id,
            resume_tick: hello.resume_tick,
            input: consumer,
            outbox: Box::new(crate::outbox::TokioOutbox(tx)),
        };
        let ctl = h.shard_ctl(route.shard).ok_or(RejectCode::Internal)?;
        if let Err(e) = ctl.try_send(ShardCtl::Join { match_id: id, req }) {
            drop(e);
            return Err(RejectCode::Busy);
        }
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session, (id, claims.slot, route.shard));
        h.metrics.sessions.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(
            session = session.0,
            match_id = %id,
            slot = claims.slot,
            route_us,
            admit_us = started.elapsed().as_micros() as u64,
            "admitted"
        );
        Ok(Admitted {
            session,
            input: producer,
            outbox: rx,
            timeline: route.timeline,
        })
    }
}

impl Admission for HostAdmission {
    async fn admit(&self, hello: &[u8], peer: SocketAddr) -> Result<Admitted, Reject> {
        match self.admit_inner(hello).await {
            Ok(a) => Ok(a),
            Err(code) => {
                tracing::debug!(%peer, code = code.name(), "join rejected");
                Err(reject(code))
            }
        }
    }

    fn rejected(&self, r: &Reject) {
        self.host.metrics.reject(r.code);
    }

    fn closed(&self, session: SessionId, why: CloseReason) {
        let entry = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
        let Some((match_id, slot, shard)) = entry else {
            return;
        };
        self.host.metrics.sessions.fetch_sub(1, Ordering::Relaxed);
        tracing::debug!(session = session.0, ?why, "session closed");
        if let Some(ctl) = self.host.shard_ctl(shard) {
            let _ = ctl.try_send(ShardCtl::Leave {
                match_id,
                slot,
                session,
            });
        }
    }
}
