//! Relay publish (§5.3.2): Welcome + full state for new or resyncing players, then the applied
//! tick blocks since each player's last delivered tick. Alloc-free in steady state (§7).
//! `publish` and the send helpers also serve state sync (`sync_mode.rs`). A message that is the
//! same for several clients (events, the match end, state chunks) is encoded once per publish
//! and the `Bytes` are shared.

use bytes::Bytes;
use rb_sim_netcode::{
    EncodeError, KickReason, MAX_FRAME_TICKS, MsgTag, NET_PROTO_VERSION, RELAY_MAX, RelayHeader,
    RosterEntry, STATE_CHUNK_MAX, StateChunk, Welcome, encode_control, write_relay,
};
use rb_sim_world::PLAYERS;

use crate::outbox::OutboxError;
use crate::player::Link;
use crate::room::{PublishReport, Room};

/// State chunks per client per tick.
const CHUNKS_PER_TICK: usize = 4;
/// Relay frames per client per tick (catch-up after a resume or a full outbox).
const RELAY_FRAMES_PER_TICK: u32 = 4;

/// State chunk frames kept for sharing within one publish.
const SHARED_CHUNKS: usize = CHUNKS_PER_TICK;

/// The frames of one publish that several clients receive. Dropped with the publish, so the
/// arena gets its space back.
#[derive(Default)]
pub(crate) struct Shared {
    ended: Option<Bytes>,
    /// (offset, frame) of this tick's saved state.
    chunks: [Option<(u32, Bytes)>; SHARED_CHUNKS],
}

pub(crate) enum Sent {
    Ok,
    Full,
    Closed,
}

impl Room {
    /// Encodes and `try_send`s to every connected client.
    pub fn publish(&mut self) -> PublishReport {
        let mut rep = PublishReport::default();
        let t = self.applied.newest();
        // The steady case (one frame per client, the events) fits without a reserve mid-publish.
        let per_client = match self.sync {
            Some(_) => MsgTag::StateDelta.max_size(),
            None => RELAY_MAX,
        };
        let need = usize::from(self.connected())
            * (per_client + self.events.len() * MsgTag::MatchEvent.max_size());
        self.arena.begin(need);
        // Events (connect, disconnect) go to everyone, best effort, but not before a player's
        // `Welcome`: it must be the first message of a session, and its roster has the same news.
        while let Some(ev) = self.events.pop() {
            let Ok(frame) = self.control_frame(&ev) else {
                continue;
            };
            for s in 0..PLAYERS {
                if self.players[s].link == Link::Connected && !self.players[s].welcome_pending {
                    let _ = self.send(s, t, frame.clone(), &mut rep);
                }
            }
        }
        let mut shared = Shared::default();
        let mut sync = self.sync.take();
        if let Some(sync) = sync.as_deref_mut() {
            sync.prepare(&self.world);
        }
        for s in 0..PLAYERS {
            if self.players[s].link != Link::Connected {
                continue;
            }
            match sync.as_deref_mut() {
                Some(sync) => self.publish_sync(sync, s, t, &mut shared, &mut rep),
                None => self.publish_one(s, t, &mut shared, &mut rep),
            }
        }
        self.sync = sync;
        rep.arena_grew = self.arena.take_grew() > 0;
        rep
    }

    fn publish_one(&mut self, s: usize, t: u32, shared: &mut Shared, rep: &mut PublishReport) {
        if self.players[s].needs_state && !self.send_state(s, t, shared, rep) {
            return;
        }
        if self.players[s].needs_state {
            return;
        }
        if self.players[s].welcome_pending {
            // Session resume: Welcome without state, then the relay after the client's tick.
            let Some(from) = self.players[s].resume_from else {
                return;
            };
            let mut w = self.welcome(s, t, from);
            w.state_len = 0;
            match self.send_control(s, &w, rep) {
                Sent::Ok => {
                    let p = &mut self.players[s];
                    p.welcome_pending = false;
                    p.resume_from = None;
                }
                Sent::Full | Sent::Closed => return,
            }
        }
        // `Ended` goes right after the relay of the end tick, before the Ending ticks' relay. Sent
        // after it, a writer that frees one outbox slot per tick gave that slot to the relay every
        // tick, and the room closed before `Ended` went out (the L3 soak's disconnects).
        let upto = self.ended_due(s).map_or(t, |end| end.min(t));
        if !self.send_relay(s, upto, t, rep) || self.players[s].needs_state {
            return;
        }
        if self.players[s].sent_upto >= upto {
            self.send_ended(s, shared, rep);
        }
        if upto < t && self.ended_due(s).is_none() {
            self.send_relay(s, t, t, rep);
        }
    }

    /// The end tick while this player's `MatchEvent::Ended` is still to be sent.
    pub(crate) fn ended_due(&self, s: usize) -> Option<u32> {
        match self.match_end {
            Some(rb_sim_netcode::MatchEvent::Ended { tick, .. }) if !self.players[s].ended_sent => {
                Some(tick)
            }
            _ => None,
        }
    }

    /// `MatchEvent::Ended`, once per player (retried while its outbox is full).
    pub(crate) fn send_ended(&mut self, s: usize, shared: &mut Shared, rep: &mut PublishReport) {
        let Some(ev) = self.match_end else { return };
        if self.players[s].ended_sent || self.players[s].link != Link::Connected {
            return;
        }
        if shared.ended.is_none() {
            shared.ended = self.control_frame(&ev).ok();
        }
        let Some(frame) = shared.ended.clone() else {
            return;
        };
        let t = self.applied.newest();
        if let Sent::Ok = self.send(s, t, frame, rep) {
            self.players[s].ended_sent = true;
        }
    }

    /// Welcome (first time) then up to 4 chunks. False when the slot was disconnected.
    fn send_state(
        &mut self,
        s: usize,
        t: u32,
        shared: &mut Shared,
        rep: &mut PublishReport,
    ) -> bool {
        let Some(state_tick) = self.state_tick else {
            return true;
        };
        let p = &self.players[s];
        if p.sys_queued || state_tick < p.want_from {
            // The state that includes the join or the resync point is saved at a later step.
            return true;
        }
        let mut offset = match p.xfer {
            Some(o) => o,
            None => {
                if self.players[s].welcome_pending {
                    let w = self.welcome(s, t, state_tick);
                    match self.send_control(s, &w, rep) {
                        Sent::Ok => {
                            let p = &mut self.players[s];
                            p.welcome_pending = false;
                            p.resume_from = None;
                        }
                        Sent::Full => return true,
                        Sent::Closed => return false,
                    }
                }
                0
            }
        };
        let total = self.state_buf.len() as u32;
        for _ in 0..CHUNKS_PER_TICK {
            let start = offset as usize;
            let end = (start + STATE_CHUNK_MAX).min(self.state_buf.len());
            let cached = shared
                .chunks
                .iter()
                .flatten()
                .find(|(at, _)| *at == offset)
                .map(|(_, f)| f.clone());
            let frame = match cached {
                Some(f) => f,
                None => {
                    let chunk = StateChunk {
                        state_tick,
                        total_len: total,
                        offset,
                        bytes: &self.state_buf[start..end],
                    };
                    let encoded = self
                        .arena
                        .frame(MsgTag::StateChunk.max_size(), |b| encode_control(&chunk, b));
                    let Ok(f) = encoded else { break };
                    if let Some(free) = shared.chunks.iter_mut().find(|c| c.is_none()) {
                        *free = Some((offset, f.clone()));
                    }
                    f
                }
            };
            match self.send(s, t, frame, rep) {
                Sent::Ok => {}
                Sent::Full => break,
                Sent::Closed => return false,
            }
            offset = end as u32;
            if end == self.state_buf.len() {
                let p = &mut self.players[s];
                p.xfer = None;
                p.needs_state = false;
                p.sent_upto = state_tick;
                return true;
            }
        }
        self.players[s].xfer = Some(offset);
        true
    }

    pub(crate) fn welcome(&self, s: usize, t: u32, state_tick: u32) -> Welcome {
        let mode = self.cfg.mode;
        let mut roster = [RosterEntry::default(); 8];
        let n = usize::from(mode.slots).min(PLAYERS);
        for (i, r) in roster.iter_mut().enumerate().take(n) {
            let p = &self.players[i];
            *r = RosterEntry {
                slot: i as u8,
                user_id: self.cfg.roster[i].or(p.user_id).unwrap_or_default(),
                connected: p.link == Link::Connected,
            };
        }
        Welcome {
            proto: NET_PROTO_VERSION,
            session: self.players[s].session().map_or(0, |id| id.0),
            slot: s as u8,
            mode: mode.net,
            tick_hz: self.world.tick_hz() as u16,
            server_tick: t,
            state_tick,
            state_len: self.state_buf.len() as u32,
            seed: self.cfg.seed,
            world_cfg: mode.id,
            input_redundancy: self.cfg.input_redundancy,
            max_predict: self.cfg.max_predict,
            hash_every: self.cfg.hash_every,
            roster_len: n as u8,
            roster,
        }
    }

    /// Relay of `sent_upto+1 ..= upto` (`upto ≤ t`, the newest tick), in frames of up to
    /// `MAX_FRAME_TICKS` (more than one only after a resume or a full outbox). False when the slot
    /// was disconnected.
    fn send_relay(&mut self, s: usize, upto: u32, t: u32, rep: &mut PublishReport) -> bool {
        let from = self.players[s].sent_upto.wrapping_add(1);
        if from > upto {
            return true;
        }
        let count = upto - from + 1;
        let in_ring = (from..=upto).all(|k| self.applied.block(k).is_some());
        if count > RELAY_FRAMES_PER_TICK * MAX_FRAME_TICKS || !in_ring {
            let p = &mut self.players[s];
            p.needs_state = true;
            p.want_from = t;
            p.xfer = None;
            return true;
        }
        let mut from = from;
        while from <= upto {
            let to = upto.min(from + MAX_FRAME_TICKS - 1);
            match self.send_relay_frame(s, from, to, t, rep) {
                Sent::Ok => from = to + 1,
                Sent::Full => return true,
                Sent::Closed => return false,
            }
        }
        true
    }

    /// One Relay frame of `from..=to`.
    fn send_relay_frame(
        &mut self,
        s: usize,
        from: u32,
        to: u32,
        t: u32,
        rep: &mut PublishReport,
    ) -> Sent {
        let p = &self.players[s];
        let every = self.hash_every();
        let hash_tick = to - to % every;
        let hash = (hash_tick >= from)
            .then(|| self.hashes.get(hash_tick).map(|h| (hash_tick, h)))
            .flatten();
        let header = RelayHeader {
            newest_tick: to,
            count: (to - from + 1) as u8,
            ack_input_tick: p.buffer.newest,
            lead_100us: p.lead.lead_100us(),
            overflow: p.overflow,
            hash,
        };
        let applied = &self.applied;
        let frame = self.arena.frame(RELAY_MAX, |b| {
            let blocks = (from..=to).filter_map(|k| applied.block(k));
            write_relay(b, &header, blocks)
        });
        let Ok(frame) = frame else {
            return Sent::Full;
        };
        let sent = self.send(s, t, frame, rep);
        if let Sent::Ok = sent {
            let p = &mut self.players[s];
            p.sent_upto = to;
            p.overflow = false;
        }
        sent
    }

    fn control_frame<T>(&mut self, msg: &T) -> Result<Bytes, EncodeError>
    where
        T: rb_sim_netcode::Control + serde::Serialize,
    {
        self.arena
            .frame(T::TAG.max_size(), |b| encode_control(msg, b))
    }

    pub(crate) fn send_control<T>(&mut self, s: usize, msg: &T, rep: &mut PublishReport) -> Sent
    where
        T: rb_sim_netcode::Control + serde::Serialize,
    {
        let t = self.applied.newest();
        match self.control_frame(msg) {
            Ok(f) => self.send(s, t, f, rep),
            Err(_) => Sent::Ok,
        }
    }

    /// One `try_send` with the drop/kick rule.
    pub(crate) fn send(&mut self, s: usize, t: u32, frame: Bytes, rep: &mut PublishReport) -> Sent {
        let len = frame.len() as u32;
        let Some(parts) = self.players[s].parts.as_mut() else {
            return Sent::Closed;
        };
        match parts.outbox.try_send(frame) {
            Ok(()) => {
                self.players[s].drop_since = None;
                rep.frames = rep.frames.saturating_add(1);
                rep.bytes = rep.bytes.saturating_add(len);
                Sent::Ok
            }
            Err(OutboxError::Full) => {
                rep.drops = rep.drops.saturating_add(1);
                let since = *self.players[s].drop_since.get_or_insert(t);
                if t.wrapping_sub(since) >= self.cfg.kick_after_drop_ticks {
                    if let Some(mut parts) = self.players[s].parts.take() {
                        self.kick_parts(&mut parts, KickReason::SlowConsumer);
                        self.players[s].parts = Some(parts);
                    }
                    rep.kicks = rep.kicks.saturating_add(1);
                    self.disconnect(s, t);
                    return Sent::Closed;
                }
                Sent::Full
            }
            Err(OutboxError::Closed) => {
                self.disconnect(s, t);
                Sent::Closed
            }
        }
    }
}
