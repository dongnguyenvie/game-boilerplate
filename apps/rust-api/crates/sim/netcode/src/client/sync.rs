//! The state-sync side of `ClientSession` (mode `StateSync`): no state transfer and no
//! prediction. `Welcome` starts (or, after a resync request, restarts) an empty `Replica`; one
//! `Input` goes out per local tick, and entities are rendered `INTERP_TICKS` behind the newest
//! snapshot that can have arrived.

use crate::clock::ClockSync;
use crate::error::DecodeError;
use crate::input::{InputFrame, MAX_REDUNDANCY, encode_input};
use crate::msg::{Ping, ResyncReason, Welcome};
use crate::quant::{QuantConfig, sync_ids};

use super::{ClientSession, ClientState, Replica};

/// Snapshots the render time stays behind.
const INTERP_TICKS: u32 = 2;
const LOCAL: usize = 16;

pub(super) struct SyncSession {
    replica: Replica,
    /// Own input per local tick.
    local: [InputFrame; LOCAL],
    /// The newest local (input) tick.
    pub(super) tick: u32,
    first: u32,
    render_q8: u32,
}

impl SyncSession {
    pub(super) fn newest_tick(&self) -> u32 {
        self.replica.newest_tick()
    }
}

impl ClientSession {
    /// The replica of a state-sync session that is running.
    pub fn replica(&self) -> Option<&Replica> {
        match self.state {
            ClientState::Running | ClientState::Resyncing => {
                self.sync.as_deref().map(|s| &s.replica)
            }
            _ => None,
        }
    }

    /// The tick (× 256) the replica is rendered at, as of the last `advance`.
    pub fn render_tick_q8(&self) -> u32 {
        self.sync.as_deref().map_or(0, |s| s.render_q8)
    }

    /// `Welcome` of a state-sync match. Allocates the replica the first time.
    pub(super) fn start_sync(
        &mut self,
        w: Welcome,
        projectile_cap: u32,
        now_us: u64,
    ) -> Result<(), DecodeError> {
        self.welcome = w;
        if self.state == ClientState::Resyncing
            && let Some(s) = self.sync.as_deref_mut()
        {
            // The server dropped its baselines; the local clock goes on.
            s.replica.reset();
            self.state = ClientState::Running;
            return Ok(());
        }
        let ids = sync_ids(projectile_cap) as u16;
        let tick = w.server_tick.saturating_add(2);
        self.predictor = None;
        self.resumable = false;
        self.sync = Some(Box::new(SyncSession {
            replica: Replica::new(QuantConfig::DEFAULT, ids),
            local: [InputFrame::default(); LOCAL],
            tick,
            first: tick + 1,
            render_q8: 0,
        }));
        self.welcome_at_us = now_us;
        self.dt_us = 1_000_000 / u32::from(w.tick_hz.max(1));
        self.clock = ClockSync::new(w.tick_hz);
        self.acked_input = tick;
        self.catch_up = 0;
        self.hold = 0;
        self.next_tick_us = now_us + u64::from(self.dt_us);
        self.state = ClientState::Running;
        self.push_control(&Ping {
            client_us: now_us as u32,
        });
        self.last_ping_us = now_us;
        Ok(())
    }

    pub(super) fn on_state_delta(&mut self, msg: &[u8]) -> Result<(), DecodeError> {
        match self.state {
            ClientState::Running => {}
            // Deltas in flight before the new Welcome: their baselines are gone.
            ClientState::Resyncing => return Ok(()),
            _ => return Err(DecodeError::BadValue),
        }
        let Some(s) = self.sync.as_deref_mut() else {
            return Err(DecodeError::BadValue);
        };
        match s.replica.apply(msg) {
            Ok(header) => {
                self.acked_input = self.acked_input.max(header.ack_input_tick);
                self.stats.lead_us = i32::from(header.lead_100us) * 100;
                let before = self.lead.snap_pending();
                self.lead.on_feedback(
                    header.lead_100us,
                    self.clock.rtt_us(),
                    self.clock.jitter_us(),
                    self.dt_us,
                );
                if !before && self.lead.snap_pending() {
                    self.stats.snaps += 1;
                }
                Ok(())
            }
            Err(e) => {
                let tick = s.replica.newest_tick();
                self.request_resync(ResyncReason::Decode, tick, 0);
                Err(e)
            }
        }
    }

    /// Sends the inputs of the `run` due ticks and moves the render time.
    pub(super) fn advance_sync(&mut self, now_us: u64, run: u32, input: InputFrame) -> u32 {
        for _ in 0..run {
            let redundancy =
                u32::from(self.welcome.input_redundancy).clamp(1, MAX_REDUNDANCY as u32);
            let acked = self.acked_input;
            let Some(s) = self.sync.as_deref_mut() else {
                return 0;
            };
            s.tick = s.tick.wrapping_add(1);
            let tick = s.tick;
            s.local[tick as usize % LOCAL] = input;
            let n = redundancy
                .min(tick.saturating_sub(acked))
                .min(tick.saturating_sub(s.first) + 1)
                .max(1);
            let mut frames = [InputFrame::default(); MAX_REDUNDANCY];
            for (i, f) in frames.iter_mut().take(n as usize).enumerate() {
                *f = s.local[(tick - i as u32) as usize % LOCAL];
            }
            let ack = s.replica.newest_tick();
            let mut buf = [0u8; 80];
            if let Ok(len) = encode_input(&mut buf, tick, ack, &frames[..n as usize]) {
                self.push_raw(&buf[..len]);
            }
        }
        // A snapshot of server tick T arrives half an RTT after T.
        let dt = u64::from(self.dt_us.max(1));
        let server_q8 = self.clock.server_tick_q8(now_us).map_or_else(
            || {
                let since = now_us.saturating_sub(self.welcome_at_us) * 256 / dt;
                (u64::from(self.welcome.server_tick) << 8) + since
            },
            u64::from,
        );
        let behind = u64::from(self.clock.rtt_us() / 2) * 256 / dt + u64::from(INTERP_TICKS) * 256;
        if let Some(s) = self.sync.as_deref_mut() {
            let q8 = server_q8.saturating_sub(behind).min(u64::from(u32::MAX)) as u32;
            // Never backwards: a better clock estimate only slows or speeds the render.
            s.render_q8 = s.render_q8.max(q8);
        }
        self.sync_stats();
        run
    }
}
