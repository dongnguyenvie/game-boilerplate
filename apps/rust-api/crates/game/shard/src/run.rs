//! The shard loop (§5.4). Allocation-free after `Shard::new` (D1): rooms live in a `Vec` with
//! `max_rooms` capacity, effects that could not be sent wait in a fixed retry array.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crossbeam_channel::{Receiver, Sender, TrySendError};
use rb_game_room::{Room, RoomJoinError, RoomStatus};

use crate::ShardConfig;
use crate::clock::{TickClock, sleep_until};
use crate::ctl::ShardCtl;
use crate::effect::Effect;
use crate::metrics::{MetricsPipe, ShardMetrics};

const RETRY: usize = 64;
/// A busy-ratio sample per window.
const BUSY_WINDOW_US: u64 = 100_000;
/// With no room, the loop still wakes this often (metrics swap, drain check).
const IDLE_WAKE_US: u64 = 50_000;
/// How long a shutdown waits for a full effect queue before giving up on an effect.
const SHUTDOWN_WAIT_US: u64 = 2_000_000;

pub(crate) struct Shard {
    cfg: ShardConfig,
    clock: TickClock,
    ctl: Receiver<ShardCtl>,
    effects: Sender<Effect>,
    pipe: MetricsPipe,
    rooms_gauge: Arc<AtomicU32>,
    rooms: Vec<Box<Room>>,
    retry: [Option<Effect>; RETRY],
    metrics: Box<ShardMetrics>,
    spare: Option<Box<ShardMetrics>>,
    draining: bool,
    woke: Option<ShardCtl>,
}

impl Shard {
    pub fn new(
        cfg: ShardConfig,
        clock: TickClock,
        ctl: Receiver<ShardCtl>,
        effects: Sender<Effect>,
        pipe: MetricsPipe,
        rooms_gauge: Arc<AtomicU32>,
    ) -> Self {
        let max = usize::from(cfg.max_rooms.max(1));
        let metrics = Box::new(ShardMetrics::new(cfg.index));
        Self {
            rooms: Vec::with_capacity(max),
            retry: core::array::from_fn(|_| None),
            cfg,
            clock,
            ctl,
            effects,
            pipe,
            rooms_gauge,
            metrics,
            spare: None,
            draining: false,
            woke: None,
        }
    }

    pub fn run(mut self) {
        if let Some(f) = self.cfg.on_thread_start.take() {
            f(self.cfg.index);
        }
        let mut next_swap = self.clock.now_us() + u64::from(self.cfg.metrics_period_ms) * 1000;
        let mut busy_from = self.clock.now_us();
        let mut busy_us = 0u64;
        loop {
            let loop_start = self.clock.now_us();
            if self.control() {
                break;
            }
            self.flush_retry();
            self.run_rooms();
            if self.draining && self.rooms.is_empty() {
                break;
            }

            let now = self.clock.now_us();
            busy_us += now - loop_start;
            if now - busy_from >= BUSY_WINDOW_US {
                let pct = busy_us * 100 / (now - busy_from).max(1);
                ShardMetrics::rec(&mut self.metrics.busy_ratio_pct, pct);
                busy_from = now;
                busy_us = 0;
            }
            if now >= next_swap {
                self.swap_metrics();
                next_swap = now + u64::from(self.cfg.metrics_period_ms) * 1000;
            }

            let mut next = now + IDLE_WAKE_US;
            for r in &self.rooms {
                next = next.min(r.next_deadline_us());
            }
            next = next.min(next_swap);
            self.woke = sleep_until(&self.clock, next, self.cfg.spin_us, &self.ctl);
        }
        self.shutdown_rooms();
        self.swap_metrics();
        let shard = self.cfg.index;
        self.send_blocking(Effect::Stopped { shard });
    }

    /// Handles up to `ctl_batch` messages. True on `Shutdown`.
    fn control(&mut self) -> bool {
        for _ in 0..self.cfg.ctl_batch {
            let m = match self.woke.take() {
                Some(m) => m,
                None => match self.ctl.try_recv() {
                    Ok(m) => m,
                    Err(_) => break,
                },
            };
            match m {
                ShardCtl::Adopt(room) => self.adopt(room),
                ShardCtl::Join { match_id, req } => {
                    match self.rooms.iter_mut().find(|r| r.match_id() == match_id) {
                        Some(room) => {
                            if let Err((why, req)) = room.join(req) {
                                let session = req.session;
                                self.send(Effect::JoinFailed {
                                    match_id,
                                    session,
                                    why,
                                    req,
                                });
                            }
                        }
                        None => {
                            let session = req.session;
                            self.send(Effect::JoinFailed {
                                match_id,
                                session,
                                why: RoomJoinError::Closed,
                                req,
                            });
                        }
                    }
                }
                ShardCtl::Leave {
                    match_id,
                    slot,
                    session,
                } => {
                    if let Some(room) = self.rooms.iter_mut().find(|r| r.match_id() == match_id) {
                        room.leave(slot, session);
                    }
                }
                ShardCtl::Drain => self.draining = true,
                ShardCtl::Shutdown => return true,
            }
        }
        false
    }

    fn adopt(&mut self, room: Box<Room>) {
        let shard = self.cfg.index;
        if self.draining || self.rooms.len() >= self.rooms.capacity() {
            self.send(Effect::RoomClosed { shard, room });
            return;
        }
        let match_id = room.match_id();
        self.rooms.push(room);
        self.rooms_gauge.fetch_add(1, Ordering::Relaxed);
        self.send(Effect::RoomStarted { shard, match_id });
    }

    fn run_rooms(&mut self) {
        let shard = self.cfg.index;
        let mut i = 0;
        'rooms: while i < self.rooms.len() {
            let now = self.clock.now_us();
            let mut n = 0;
            while n < self.cfg.max_catch_up && self.rooms[i].next_deadline_us() <= now {
                n += 1;
                let deadline = self.rooms[i].next_deadline_us();
                ShardMetrics::rec(&mut self.metrics.lateness_us, now - deadline);
                let room = &mut self.rooms[i];
                let a = self.clock.now_us();
                let step = catch_unwind(AssertUnwindSafe(|| room.step(now)));
                let b = self.clock.now_us();
                let publish = match step {
                    Ok(s) => catch_unwind(AssertUnwindSafe(|| room.publish())).map(|p| (s, p)),
                    Err(e) => Err(e),
                };
                let c = self.clock.now_us();
                match publish {
                    Ok((s, p)) => {
                        let m = &mut *self.metrics;
                        ShardMetrics::rec(&mut m.step_us, b - a);
                        ShardMetrics::rec(&mut m.publish_us, c - b);
                        m.c.ticks += 1;
                        m.c.input_late += u64::from(s.inputs_late);
                        m.c.input_missing += u64::from(s.inputs_missing);
                        m.c.input_overflow += u64::from(s.overflow);
                        m.c.frames += u64::from(p.frames);
                        m.c.bytes_out += u64::from(p.bytes);
                        m.c.outbox_drops += u64::from(p.drops);
                        m.c.kicks += u64::from(p.kicks);
                        m.c.arena_grew += u64::from(p.arena_grew);
                    }
                    Err(panic) => {
                        self.metrics.c.panics += 1;
                        let mut room = self.rooms.swap_remove(i);
                        self.rooms_gauge.fetch_sub(1, Ordering::Relaxed);
                        // Endpoints held by the failed room go back to the side runtime too.
                        while let Some(parts) = room.retired() {
                            self.send(Effect::DropSession(parts));
                        }
                        let match_id = room.match_id();
                        let tick = room.tick();
                        self.send(Effect::RoomFailed {
                            shard,
                            match_id,
                            tick,
                            room,
                            panic,
                        });
                        continue 'rooms;
                    }
                }
            }
            // D5: still behind after the catch-up budget: skip ahead.
            let deadline = self.rooms[i].next_deadline_us();
            if n == self.cfg.max_catch_up && deadline <= now {
                let hz = u64::from(self.rooms[i].timeline().hz());
                let skipped = ((now - deadline) * hz / 1_000_000).max(1) as u32;
                self.rooms[i].timeline().shift(skipped);
                self.metrics.c.ticks_dropped += u64::from(skipped);
            }
            self.forward(i);
            if self.rooms[i].status() == RoomStatus::Closed {
                let room = self.rooms.swap_remove(i);
                self.rooms_gauge.fetch_sub(1, Ordering::Relaxed);
                self.send(Effect::RoomClosed { shard, room });
                continue;
            }
            i += 1;
        }
    }

    /// Room effects (kept by the room until sent) and retired sessions.
    fn forward(&mut self, i: usize) {
        let shard = self.cfg.index;
        let match_id = self.rooms[i].match_id();
        while let Some(&effect) = self.rooms[i].peek_effect() {
            match self.effects.try_send(Effect::Room {
                shard,
                match_id,
                effect,
            }) {
                Ok(()) => self.rooms[i].effect_sent(),
                Err(_) => break,
            }
        }
        while let Some(parts) = self.rooms[i].retired() {
            self.send(Effect::DropSession(parts));
        }
        if let Some(d) = self.rooms[i].desync_state() {
            self.send(Effect::Desync(d));
        }
    }

    /// `try_send`, or park in the retry array.
    fn send(&mut self, e: Effect) {
        let e = match self.effects.try_send(e) {
            Ok(()) => return,
            Err(TrySendError::Full(e) | TrySendError::Disconnected(e)) => e,
        };
        if let Some(slot) = self.retry.iter_mut().find(|s| s.is_none()) {
            *slot = Some(e);
        }
        // Retry array full: the side runtime is stuck; the effect is dropped here (counted as a
        // panic-class problem by the host's queue-depth alarm).
    }

    fn flush_retry(&mut self) {
        for slot in &mut self.retry {
            if let Some(e) = slot.take() {
                match self.effects.try_send(e) {
                    Ok(()) => {}
                    Err(TrySendError::Full(e) | TrySendError::Disconnected(e)) => {
                        *slot = Some(e);
                        return;
                    }
                }
            }
        }
    }

    fn swap_metrics(&mut self) {
        self.metrics.c.rooms = self.rooms.len() as u32;
        self.metrics.c.players = self.rooms.iter().map(|r| u32::from(r.connected())).sum();
        if self.spare.is_none() {
            self.spare = self.pipe.empty_rx.try_recv().ok();
        }
        let Some(fresh) = self.spare.take() else {
            return;
        };
        let full = core::mem::replace(&mut self.metrics, fresh);
        match self.pipe.full_tx.try_send(full) {
            Ok(()) => {}
            Err(TrySendError::Full(full) | TrySendError::Disconnected(full)) => {
                // Nobody reads: keep counting into the same set.
                let fresh = core::mem::replace(&mut self.metrics, full);
                self.spare = Some(fresh);
            }
        }
        self.metrics.shard = self.cfg.index;
    }

    /// Shutdown: every room ends as aborted, its effects and sessions are handed back.
    fn shutdown_rooms(&mut self) {
        let shard = self.cfg.index;
        while let Some(mut room) = self.rooms.pop() {
            self.rooms_gauge.fetch_sub(1, Ordering::Relaxed);
            room.abort();
            let match_id = room.match_id();
            while let Some(&effect) = room.peek_effect() {
                self.send_blocking(Effect::Room {
                    shard,
                    match_id,
                    effect,
                });
                room.effect_sent();
            }
            while let Some(parts) = room.retired() {
                self.send_blocking(Effect::DropSession(parts));
            }
            self.send_blocking(Effect::RoomClosed { shard, room });
        }
        for slot in &mut self.retry {
            if let Some(e) = slot.take() {
                let _ = self
                    .effects
                    .send_timeout(e, std::time::Duration::from_micros(SHUTDOWN_WAIT_US));
            }
        }
    }

    /// The exit path may wait (bounded) for the side runtime.
    fn send_blocking(&self, e: Effect) {
        let _ = self
            .effects
            .send_timeout(e, std::time::Duration::from_micros(SHUTDOWN_WAIT_US));
    }
}
