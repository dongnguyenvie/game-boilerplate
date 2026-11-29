//! `Room`: lifecycle, join/leave and `step` (§5.3.1). `publish` is in `relay_mode.rs` and
//! `sync_mode.rs`.

use std::sync::Arc;

use rb_sim_netcode::{
    HashRing, Inbound, InputFrame, KickReason, MAX_TICK_COMMANDS, MatchEvent, MatchId,
    ResyncReason, SessionId, SysCmd, TickInputs, TickTimeline, sanitize, to_commands,
};
use rb_sim_world::{PLAYERS, World, WorldConfig, WorldError};

use crate::applied::AppliedRing;
use crate::arena::FrameArena;
use crate::config::RoomConfig;
use crate::desync::{DesyncState, KeptStates};
use crate::effect::{MatchResult, RoomEffect};
use crate::player::{JoinRequest, Link, Player, SessionParts};
use crate::sync_mode::SyncState;

/// Inputs drained per slot per tick (§5.3.1 step 1).
const DRAIN_MAX: usize = 64;
/// How far ahead of the room an input may be (the jitter ring).
const EARLY_MAX: u32 = 64;
/// An open room's takeover queues two commands for a slot (the bot's `Leave`, the human's `Join`).
const SYS_QUEUE: usize = 2 * PLAYERS;
/// A resume is served from the applied ring while the client is at most this many ticks behind
/// (the join tick's step adds one, publish catches up in frames of `MAX_FRAME_TICKS`).
const RESUME_MAX: u32 = crate::applied::APPLIED as u32 - 8;
const EFFECTS: usize = 32;
const EVENTS: usize = 16;
const RETIRED: usize = 2 * PLAYERS;
/// The Ending phase: 2 s.
const ENDING_SECS: u32 = 2;
/// One Desync effect per slot per 10 s.
const DESYNC_EVERY_SECS: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomStatus {
    Running,
    Ending { until_tick: u32 },
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomJoinError {
    #[error("slot outside the mode")]
    BadSlot,
    /// Also a bot slot: no session ever takes one.
    #[error("user not in the roster of this slot")]
    NotInRoster,
    #[error("the match is over")]
    Closed,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StepReport {
    pub tick: u32,
    pub inputs_late: u16,
    pub inputs_missing: u16,
    pub inputs_early: u16,
    pub overflow: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PublishReport {
    pub frames: u16,
    pub bytes: u32,
    pub drops: u16,
    pub kicks: u8,
    pub arena_grew: bool,
}

/// A small fixed FIFO (no allocation after `new`).
pub(crate) struct Fifo<T: Copy, const N: usize> {
    items: [T; N],
    head: usize,
    len: usize,
}

impl<T: Copy, const N: usize> Fifo<T, N> {
    /// `fill` only initializes the storage.
    pub fn new(fill: T) -> Self {
        Self {
            items: [fill; N],
            head: 0,
            len: 0,
        }
    }
    pub fn push(&mut self, v: T) -> bool {
        if self.len == N {
            return false;
        }
        self.items[(self.head + self.len) % N] = v;
        self.len += 1;
        true
    }
    pub fn peek(&self) -> Option<&T> {
        (self.len > 0).then(|| &self.items[self.head])
    }
    pub fn pop(&mut self) -> Option<T> {
        let v = *self.peek()?;
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(v)
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn get(&self, i: usize) -> T {
        self.items[(self.head + i) % N]
    }
    /// Keeps the items for which `keep` is true, in order.
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let n = self.len;
        let mut w = 0;
        for i in 0..n {
            let v = self.get(i);
            if keep(&v) {
                self.items[(self.head + w) % N] = v;
                w += 1;
            }
        }
        self.len = w;
    }
}

pub struct Room {
    pub(crate) cfg: RoomConfig,
    pub(crate) world: World,
    pub(crate) timeline: Arc<TickTimeline>,
    pub(crate) players: [Player; PLAYERS],
    pub(crate) applied: AppliedRing,
    pub(crate) hashes: HashRing,
    pub(crate) arena: FrameArena,
    pub(crate) state_buf: Vec<u8>,
    /// `state_buf` holds the state after this tick.
    pub(crate) state_tick: Option<u32>,
    pub(crate) status: RoomStatus,
    sys: Fifo<SysCmd, SYS_QUEUE>,
    effects: Fifo<RoomEffect, EFFECTS>,
    /// MatchEnded is never dropped: kept apart from the bounded effect queue.
    ended: Option<MatchResult>,
    pub(crate) events: Fifo<MatchEvent, EVENTS>,
    retired: [Option<SessionParts>; RETIRED],
    empty_since: Option<u32>,
    pub(crate) match_end: Option<MatchEvent>,
    /// Set in a state-sync mode.
    pub(crate) sync: Option<Box<SyncState>>,
    /// Bit i: a bot is in the world at slot i (after the commands applied so far).
    bots_live: u8,
    /// Open rooms: the last `RoomEffect::Seats` sent.
    seats_sent: Option<u8>,
    /// Agent debug: states at hash ticks for a desync dump (`cfg.keep_states`).
    kept: KeptStates,
}

impl Room {
    /// Builds everything (world, rings, arena, `state_buf` reserved to `state_size_max`).
    /// Side runtime only (D1).
    pub fn new(cfg: RoomConfig, timeline: Arc<TickTimeline>) -> Result<Room, WorldError> {
        // The match's bots are in the world of tick 0 (spawn point = slot); every client loads
        // this world's state before it simulates, so all peers start with the same bots (D11).
        let world = World::new(WorldConfig {
            seed: cfg.seed,
            bot_mask: cfg.bots,
            connected_mask: cfg.bots,
            ..cfg.mode.world
        })?;
        let state_size = world.state_size_max() as usize;
        let state_buf = Vec::with_capacity(state_size);
        let kept = KeptStates::new(
            cfg.keep_states,
            state_size,
            cfg.match_id,
            cfg.mode.id,
            cfg.seed,
        );
        let applied = AppliedRing::new(TickInputs::from_world(&world));
        let sync = SyncState::for_mode(cfg.mode, world.config().projectile_cap);
        let mut room = Room {
            players: core::array::from_fn(|i| Player::new(cfg.roster[i])),
            arena: FrameArena::new(cfg.arena_bytes as usize),
            cfg,
            world,
            timeline,
            applied,
            hashes: HashRing::default(),
            state_buf,
            state_tick: None,
            status: RoomStatus::Running,
            sys: Fifo::new(SysCmd::default()),
            effects: Fifo::new(RoomEffect::Started),
            ended: None,
            events: Fifo::new(MatchEvent::PlayerConnected { slot: 0 }),
            retired: core::array::from_fn(|_| None),
            empty_since: Some(0),
            match_end: None,
            sync,
            bots_live: cfg.bots,
            seats_sent: None,
            kept,
        };
        room.effects.push(RoomEffect::Started);
        Ok(room)
    }

    pub fn match_id(&self) -> MatchId {
        self.cfg.match_id
    }

    pub fn config(&self) -> &RoomConfig {
        &self.cfg
    }

    pub fn tick(&self) -> u32 {
        self.world.tick_count()
    }

    pub fn next_deadline_us(&self) -> u64 {
        self.timeline
            .deadline_us(self.world.tick_count().wrapping_add(1))
    }

    pub fn timeline(&self) -> &Arc<TickTimeline> {
        &self.timeline
    }

    pub fn status(&self) -> RoomStatus {
        self.status
    }

    /// Players with a live session.
    pub fn connected(&self) -> u8 {
        self.players
            .iter()
            .filter(|p| p.link == Link::Connected)
            .count() as u8
    }

    /// The slot gets the session; an existing session is retired (`Kick{Replaced}`). Queues
    /// `SysCmd::Join` for the next tick when the slot is not in the world. Alloc-free. On an
    /// error the request comes back (D1: the shard forwards it in `Effect::JoinFailed`).
    #[allow(clippy::result_large_err)]
    pub fn join(&mut self, req: JoinRequest) -> Result<(), (RoomJoinError, JoinRequest)> {
        let err = if self.status != RoomStatus::Running {
            Some(RoomJoinError::Closed)
        } else if req.slot >= self.cfg.mode.slots || usize::from(req.slot) >= PLAYERS {
            Some(RoomJoinError::BadSlot)
        } else if self.cfg.mode.open {
            // Any member may take a bot slot; the API hands out each slot once. Refused: a slot
            // another human holds (connected or inside the grace).
            let p = &self.players[usize::from(req.slot)];
            (p.link != Link::Empty && p.user_id != Some(req.user_id))
                .then_some(RoomJoinError::NotInRoster)
        } else if self.cfg.bots & (1 << req.slot) != 0
            || self.cfg.roster[usize::from(req.slot)].is_some_and(|u| u != req.user_id)
        {
            Some(RoomJoinError::NotInRoster)
        } else {
            None
        };
        if let Some(e) = err {
            return Err((e, req));
        }
        let JoinRequest {
            slot,
            session,
            user_id,
            resume_tick,
            input,
            outbox,
        } = req;
        let parts = SessionParts {
            session,
            input,
            outbox,
        };
        let t = self.world.tick_count();
        let s = usize::from(slot);
        if let Some(mut old) = self.players[s].parts.take() {
            self.kick_parts(&mut old, KickReason::Replaced);
            self.retire(old);
        }
        let p = &mut self.players[s];
        let was_connected = p.link == Link::Connected;
        p.parts = Some(parts);
        p.link = Link::Connected;
        p.user_id = Some(user_id);
        // Session resume: the slot is still in the world and the ticks after the client's
        // confirmed tick are still in the applied ring, so a relay replaces the full state.
        let applied = &self.applied;
        // State sync never resumes: a new session always starts from full records.
        let relay = self.sync.is_none();
        let resume = resume_tick.filter(|&r| {
            relay
                && p.in_world
                && r <= t
                && t - r < RESUME_MAX
                && (r.wrapping_add(1)..=t).all(|k| applied.block(k).is_some())
        });
        p.needs_state = resume.is_none();
        p.resume_from = resume;
        p.welcome_pending = true;
        p.want_from = t.wrapping_add(1);
        p.xfer = None;
        if let Some(r) = resume {
            p.sent_upto = r;
        }
        p.buffer.clear();
        p.lead.clear();
        p.missing = 0;
        p.overflow = false;
        p.drop_since = None;
        p.ended_sent = false;
        let in_world = p.in_world;
        let queued = p.sys_queued;
        if self.cfg.mode.open && !in_world {
            self.take_over(slot);
        } else if in_world && queued {
            // A grace Leave was queued: the player is back in time.
            self.sys.retain(|c| *c != SysCmd::Leave { slot });
            self.players[s].sys_queued = false;
        } else if !in_world && !queued && self.sys.push(SysCmd::Join { slot, bot: false }) {
            self.players[s].sys_queued = true;
        }
        self.empty_since = None;
        if !was_connected {
            self.push_effect(RoomEffect::PlayerConnected(slot));
            self.events.push(MatchEvent::PlayerConnected { slot });
        }
        Ok(())
    }

    /// Disconnects `slot` if `session` is still its session (a stale id is ignored).
    pub fn leave(&mut self, slot: u8, session: SessionId) {
        let s = usize::from(slot);
        if s < PLAYERS && self.players[s].session() == Some(session) {
            let t = self.world.tick_count();
            self.disconnect(s, t);
        }
    }

    /// Drains inputs, builds `TickInputs`, applies and ticks, records the applied inputs, the
    /// hash and the match-end rule. Alloc-free.
    pub fn step(&mut self, now_us: u64) -> StepReport {
        // Time comes in the packets (`recv_us`); `now_us` is kept for the state-sync mode (C12).
        let _ = now_us;
        let mut rep = StepReport::default();
        if self.status == RoomStatus::Closed {
            return rep;
        }
        let last = self.world.tick_count();
        let t = last.wrapping_add(1);
        let hz = self.world.tick_hz();

        // 1. Drain the input rings.
        for s in 0..PLAYERS {
            self.drain(s, last, hz, &mut rep);
        }

        // 2. Build this tick's inputs.
        let prev = *self.applied.prev();
        let mut cur = TickInputs {
            tick: t,
            active: prev.active,
            ..TickInputs::default()
        };
        let mut sys_slots = 0u8;
        // Open rooms: slots a human left at this tick; a bot joins them at the next.
        let mut rebot = 0u8;
        while let Some(c) = self.sys.peek().copied() {
            let slot = match c {
                SysCmd::Join { slot, .. } | SysCmd::Leave { slot } => slot,
            };
            // One system command per slot per tick; the rest wait.
            if sys_slots & (1 << slot) != 0 || !cur.push_sys(c) {
                break;
            }
            self.sys.pop();
            sys_slots |= 1 << slot;
            let bit = 1u8 << slot;
            let still_queued = self.queued_for(slot);
            let p = &mut self.players[usize::from(slot)];
            p.sys_queued = still_queued;
            match c {
                SysCmd::Join { bot: true, .. } => self.bots_live |= bit,
                SysCmd::Join { bot: false, .. } => {
                    cur.active |= bit;
                    p.in_world = true;
                    p.last_input = InputFrame::default();
                }
                // A slot holds a bot or a human, never both: this is the bot's Leave.
                SysCmd::Leave { .. } if !p.in_world => self.bots_live &= !bit,
                SysCmd::Leave { .. } => {
                    cur.active &= !bit;
                    p.in_world = false;
                    if matches!(p.link, Link::Disconnected { .. }) {
                        p.link = Link::Empty;
                    }
                    if self.cfg.mode.open {
                        rebot |= bit;
                    }
                }
            }
        }
        if rebot != 0 {
            self.rebot(rebot);
        }
        let neutral = self.cfg.neutral_after_ticks;
        for s in 0..PLAYERS {
            if !cur.has(s) {
                continue;
            }
            let p = &mut self.players[s];
            let f = match p.buffer.take(t) {
                Some(f) => {
                    p.missing = 0;
                    f
                }
                None => {
                    p.missing = p.missing.saturating_add(1);
                    rep.inputs_missing = rep.inputs_missing.saturating_add(1);
                    if p.missing >= neutral {
                        InputFrame::default()
                    } else {
                        p.last_input
                    }
                }
            };
            p.last_input = f;
            cur.inputs[s] = f;
        }

        // 3. Apply and tick.
        let mut cmds = [rb_sim_contract::Command::default(); MAX_TICK_COMMANDS];
        let n = to_commands(&cur, &mut cmds);
        self.world.apply(&cmds[..n]);
        self.world.tick();

        // 4–5. Record and hash.
        self.applied.push(&cur);
        if t.is_multiple_of(u32::from(self.cfg.hash_every)) {
            self.hashes.push(t, self.world.state_hash());
            self.kept.save(t, self.cfg.hash_every, &self.world);
        }

        // 6. Match end.
        match self.status {
            RoomStatus::Running if t == self.cfg.mode.match_ticks => self.end_match(t, false),
            RoomStatus::Ending { until_tick } if t >= until_tick => self.close(),
            _ => {}
        }

        // 7. Grace and empty close.
        let mut any_connected = false;
        for s in 0..PLAYERS {
            let p = &self.players[s];
            match p.link {
                Link::Connected => any_connected = true,
                Link::Disconnected { since }
                    if p.in_world
                        && !p.sys_queued
                        && t.wrapping_sub(since) >= self.cfg.reconnect_grace_ticks
                        && self.sys.push(SysCmd::Leave { slot: s as u8 }) =>
                {
                    self.players[s].sys_queued = true;
                }
                _ => {}
            }
        }
        if self.status == RoomStatus::Running {
            if any_connected {
                self.empty_since = None;
            } else {
                let since = *self.empty_since.get_or_insert(t);
                if t.wrapping_sub(since) >= self.cfg.empty_close_ticks {
                    self.end_match(t, true);
                    self.close();
                }
            }
        }

        // 8. Full state for the players that wait for one.
        self.save_state_if_needed(t);

        // 9. Open rooms: publish the human-held seats when they change.
        if self.cfg.mode.open && self.status == RoomStatus::Running {
            let seats = self.seats();
            if self.seats_sent != Some(seats) && self.push_effect(RoomEffect::Seats(seats)) {
                self.seats_sent = Some(seats);
            }
        }

        rep.tick = t;
        rep
    }

    fn drain(&mut self, s: usize, last: u32, hz: u32, rep: &mut StepReport) {
        let mut popped = 0;
        let mut disconnect = false;
        let mut left = false;
        loop {
            let p = &mut self.players[s];
            let Some(parts) = p.parts.as_mut() else {
                return;
            };
            if popped == DRAIN_MAX {
                p.overflow = true;
                rep.overflow = rep.overflow.saturating_add(1);
                break;
            }
            let Ok(m) = parts.input.pop() else {
                disconnect = parts.input.is_abandoned();
                break;
            };
            popped += 1;
            match m {
                Inbound::Input(pk) => {
                    let deadline = self.timeline.deadline_us(pk.newest_tick);
                    p.lead.push(deadline as i64 - pk.recv_us as i64);
                    let n = usize::from(pk.count).min(pk.frames.len());
                    for (i, f) in pk.frames[..n].iter().enumerate() {
                        let ft = pk.newest_tick.wrapping_sub(i as u32);
                        if ft <= last {
                            // Older redundant copies are expected; only a late newest frame
                            // means the client's lead is too small.
                            if i == 0 {
                                rep.inputs_late = rep.inputs_late.saturating_add(1);
                            }
                        } else if ft > last.wrapping_add(EARLY_MAX) {
                            // `last + 1 + EARLY_MAX` would share a ring index with `last + 1`.
                            rep.inputs_early = rep.inputs_early.saturating_add(1);
                        } else {
                            p.buffer.put(ft, sanitize(*f));
                        }
                    }
                }
                Inbound::Resync(r) => {
                    if !p.needs_state {
                        p.needs_state = true;
                        p.resume_from = None;
                        p.want_from = last.wrapping_add(1);
                        p.xfer = None;
                    }
                    if r.reason == ResyncReason::Desync {
                        let every = DESYNC_EVERY_SECS * hz;
                        let due = p.last_desync.is_none_or(|d| last.wrapping_sub(d) >= every);
                        if due {
                            p.last_desync = Some(last);
                            self.push_effect(RoomEffect::Desync {
                                slot: s as u8,
                                tick: r.tick,
                            });
                            if let Some(server) = self.hashes.get(r.tick) {
                                self.kept.capture(s as u8, r.tick, r.client_hash, server);
                            }
                        }
                    }
                }
                Inbound::Leave => {
                    disconnect = true;
                    left = true;
                    break;
                }
            }
        }
        if disconnect {
            self.disconnect(s, last);
            if self.cfg.mode.open && left {
                // An open room gives the slot back now, not after the grace.
                self.release(s as u8);
            }
        }
    }

    /// Open rooms: the slots a human holds (connected, inside the grace, or a join queued).
    pub fn seats(&self) -> u8 {
        self.players
            .iter()
            .enumerate()
            .filter(|(_, p)| p.link != Link::Empty)
            .fold(0, |m, (i, _)| m | 1 << i)
    }

    fn queued_for(&self, slot: u8) -> bool {
        (0..self.sys.len()).any(|i| match self.sys.get(i) {
            SysCmd::Join { slot: s, .. } | SysCmd::Leave { slot: s } => s == slot,
        })
    }

    fn sys_has(&self, c: SysCmd) -> bool {
        (0..self.sys.len()).any(|i| self.sys.get(i) == c)
    }

    /// Open rooms, a session joins a slot that is not in the world: the bot there (or about to
    /// come back) leaves, and the human joins at the next tick.
    fn take_over(&mut self, slot: u8) {
        let bot_join = SysCmd::Join { slot, bot: true };
        let leave = SysCmd::Leave { slot };
        let join = SysCmd::Join { slot, bot: false };
        self.sys.retain(|c| *c != bot_join);
        if self.bots_live & (1 << slot) != 0 && !self.sys_has(leave) {
            let _ = self.sys.push(leave);
        }
        if !self.sys_has(join) {
            let _ = self.sys.push(join);
        }
        self.players[usize::from(slot)].sys_queued = self.queued_for(slot);
    }

    /// Open rooms, a human gave the slot up: it goes back to a bot.
    fn release(&mut self, slot: u8) {
        let s = usize::from(slot);
        let leave = SysCmd::Leave { slot };
        // A join that was never applied: the bot stays (or comes back).
        self.sys.retain(|c| *c != SysCmd::Join { slot, bot: false });
        if self.players[s].in_world {
            // `step` queues the bot once this Leave is applied.
            if !self.sys_has(leave) {
                let _ = self.sys.push(leave);
            }
        } else {
            if self.sys_has(leave) {
                // The bot's Leave for the takeover was not applied yet: the bot stays.
                self.sys.retain(|c| *c != leave);
            } else {
                self.rebot(1 << slot);
            }
            self.players[s].link = Link::Empty;
        }
        self.players[s].sys_queued = self.queued_for(slot);
    }

    /// Queues a bot `Join` for each slot of `mask` that nobody holds or claims.
    fn rebot(&mut self, mask: u8) {
        for s in 0..PLAYERS {
            let slot = s as u8;
            if mask & (1 << s) == 0
                || self.bots_live & (1 << s) != 0
                || self.players[s].link != Link::Empty
                || self.queued_for(slot)
            {
                continue;
            }
            if self.sys.push(SysCmd::Join { slot, bot: true }) {
                self.players[s].sys_queued = true;
            }
        }
    }

    /// Saves `state_buf` when a player waits for a state newer than the saved one and nobody
    /// is in the middle of a transfer (that would change the bytes under them).
    fn save_state_if_needed(&mut self, t: u32) {
        if self.sync.is_some() {
            return; // State sync sends no full state.
        }
        let mut want = false;
        for p in &self.players {
            if p.link != Link::Connected {
                continue;
            }
            if p.xfer.is_some() {
                return;
            }
            if p.needs_state && !p.sys_queued && self.state_tick.is_none_or(|st| st < p.want_from) {
                want = true;
            }
        }
        if want {
            self.world.save_into(&mut self.state_buf);
            self.state_tick = Some(t);
        }
    }

    fn end_match(&mut self, t: u32, aborted: bool) {
        if self.ended.is_some() || self.match_end.is_some() {
            return;
        }
        let kills = self.world.players().kills;
        let mut scores = [0u32; 8];
        scores[..PLAYERS].copy_from_slice(&kills[..PLAYERS]);
        let best = scores.iter().copied().max().unwrap_or(0);
        let at_best = scores.iter().filter(|&&k| k == best).count();
        let winner = if aborted || at_best != 1 {
            None
        } else {
            scores.iter().position(|&k| k == best).map(|i| i as u8)
        };
        let mut roster = self.cfg.roster;
        for (r, p) in roster.iter_mut().zip(&self.players) {
            if r.is_none() {
                *r = p.user_id;
            }
        }
        self.ended = Some(MatchResult {
            match_id: self.cfg.match_id,
            mode: self.cfg.mode.id,
            end_tick: t,
            aborted,
            winner,
            scores,
            roster,
        });
        self.match_end = Some(MatchEvent::Ended {
            tick: t,
            winner,
            scores,
        });
        let until_tick = t.wrapping_add(ENDING_SECS * self.world.tick_hz());
        self.status = RoomStatus::Ending { until_tick };
    }

    /// Ends the match now as aborted (shard shutdown) and closes the room.
    pub fn abort(&mut self) {
        if self.status != RoomStatus::Closed {
            let t = self.world.tick_count();
            self.end_match(t, true);
            self.close();
        }
    }

    /// Drops every session (into `retired`) and stops the room.
    fn close(&mut self) {
        for s in 0..PLAYERS {
            if let Some(parts) = self.players[s].parts.take() {
                self.retire(parts);
                self.players[s].link = Link::Empty;
            }
        }
        self.status = RoomStatus::Closed;
    }

    /// A session is gone: its endpoints go to `retired`, the slot waits for a reconnect.
    pub(crate) fn disconnect(&mut self, s: usize, t: u32) {
        let Some(parts) = self.players[s].parts.take() else {
            return;
        };
        self.retire(parts);
        let p = &mut self.players[s];
        p.link = if p.in_world || p.sys_queued {
            Link::Disconnected { since: t }
        } else {
            Link::Empty
        };
        p.needs_state = false;
        p.welcome_pending = false;
        p.xfer = None;
        p.buffer.clear();
        let slot = s as u8;
        self.push_effect(RoomEffect::PlayerDisconnected(slot));
        self.events.push(MatchEvent::PlayerDisconnected { slot });
    }

    pub(crate) fn kick_parts(&mut self, parts: &mut SessionParts, reason: KickReason) {
        let kick = rb_sim_netcode::Kick { reason };
        let max = rb_sim_netcode::MsgTag::Kick.max_size();
        if let Ok(frame) = self
            .arena
            .frame(max, |b| rb_sim_netcode::encode_control(&kick, b))
        {
            let _ = parts.outbox.try_send(frame);
        }
    }

    fn retire(&mut self, parts: SessionParts) {
        match self.retired.iter_mut().find(|r| r.is_none()) {
            Some(r) => *r = Some(parts),
            // The shard drains `retired` every loop; 16 at once is a bug upstream. Dropping here
            // frees memory on the shard thread (the one exception to D1).
            None => drop(parts),
        }
    }

    fn push_effect(&mut self, e: RoomEffect) -> bool {
        // Bounded: the shard forwards effects every loop; an overflow drops the newest.
        self.effects.push(e)
    }

    /// The next effect for the shard; kept until `effect_sent()`. MatchEnded is never dropped.
    pub fn peek_effect(&mut self) -> Option<&RoomEffect> {
        if self.effects.len() == 0
            && let Some(r) = self.ended.take()
        {
            self.effects.push(RoomEffect::MatchEnded(r));
        }
        self.effects.peek()
    }

    pub fn effect_sent(&mut self) {
        self.effects.pop();
    }

    /// Agent debug: the room's state at a client's desync tick, once per room
    /// (`RoomConfig::keep_states`); the shard forwards it as `Effect::Desync`.
    pub fn desync_state(&mut self) -> Option<Box<DesyncState>> {
        self.kept.take()
    }

    /// One retired session per call; the shard forwards it as `Effect::DropSession`.
    pub fn retired(&mut self) -> Option<SessionParts> {
        self.retired.iter_mut().find_map(Option::take)
    }

    pub(crate) fn hash_every(&self) -> u32 {
        u32::from(self.cfg.hash_every)
    }
}
