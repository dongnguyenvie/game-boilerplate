//! The online sim (server spec §5.10.5, F1): a `ClientSession` (prediction + rollback) behind the
//! same snapshot/input/event surface as `Sim`, plus the `net_*` calls the TS `NetClient` uses.
//! Inbox, outbox, snapshot and events are allocated once in `new`.

use rb_sim_contract::{Command, CommandKind, EVENT_CAP, MAX_PLAYERS, PROJECTILE_CAP, slot_layout};
use rb_sim_netcode::client::{ClientConfig, ClientSession, MAX_PREDICT_CAP};
use rb_sim_netcode::{InputFrame, net_fingerprint, online_world};
use rb_sim_world::World;
use wasm_bindgen::prelude::*;

use crate::smooth::Smoother;
use crate::{
    CMD_WORDS, CullRect, EVENT_WORDS, INPUT_STAGE, STATIC_BYTES, SnapshotWriter, ptr, write_static,
};

/// Received messages are copied here by JS before `net_on_message` / `net_hello`.
pub const INBOX_BYTES: u32 = 16 * 1024;

const NO_CULL: CullRect = CullRect {
    cx: 0.0,
    cy: 0.0,
    half_w: f32::MAX,
    half_h: f32::MAX,
};

fn us(ms: f64) -> u64 {
    if ms <= 0.0 { 0 } else { (ms * 1000.0) as u64 }
}

#[wasm_bindgen]
pub struct NetSim {
    session: ClientSession,
    inbox: Vec<u8>,
    input_words: Vec<u32>,
    /// Own input for the next `net_advance`: the last `Input` command pushed, plus the
    /// buttons pressed since a tick's input last carried them.
    latched: InputFrame,
    /// Buttons of the newest `Input` command: what stays down after a tick.
    held_buttons: u16,
    /// Buttons of every `Input` pushed since a tick's input last carried them (a tap shorter
    /// than a tick), not those of earlier inputs: a release then shows in the next tick.
    pressed: u16,
    snap: Vec<u32>,
    writer: Option<SnapshotWriter>,
    /// The tick rate the slot header was written for.
    writer_hz: u32,
    statics: Vec<u32>,
    static_version: u32,
    events: Vec<u32>,
    event_count: u32,
    smooth: Smoother,
    /// Word index of the pose block in `snap`.
    pose_at: usize,
}

impl NetSim {
    pub fn session(&self) -> &ClientSession {
        &self.session
    }
}

impl NetSim {
    /// State sync: the slot image comes from the replica, not from a world.
    fn write_replica(&mut self, cull: CullRect, flags: u32) {
        let hz = self.session.stats().tick_hz;
        if self.writer.is_none() || self.writer_hz != hz {
            // Once per match: the slot header comes from a placeholder world of the same rate.
            let Some(mut cfg) = online_world(1) else {
                return;
            };
            cfg.tick_hz = hz;
            let Ok(world) = World::new(cfg) else {
                return;
            };
            let layout = slot_layout(MAX_PLAYERS + PROJECTILE_CAP);
            self.writer = Some(SnapshotWriter::new(&world, layout, &mut self.snap));
            self.writer_hz = hz;
        }
        let (Some(replica), Some(wr)) = (self.session.replica(), self.writer.as_mut()) else {
            return;
        };
        wr.write_replica(
            replica,
            self.session.render_tick_q8(),
            self.session.predicted_tick(),
            hz,
            &mut self.snap,
            cull,
            flags,
            self.static_version,
        );
    }
}

#[wasm_bindgen]
impl NetSim {
    /// `max_predict` caps `Welcome.max_predict` (0 = the default `MAX_PREDICT_CAP`).
    #[wasm_bindgen(constructor)]
    pub fn new(max_predict: u8) -> NetSim {
        let cfg = ClientConfig {
            world: online_world,
            max_predict_cap: if max_predict == 0 {
                MAX_PREDICT_CAP
            } else {
                max_predict
            },
            input_delay: true,
        };
        // Online worlds have no decor (F1: decor is a gap, see decisions.md).
        let layout = slot_layout(MAX_PLAYERS + PROJECTILE_CAP);
        let mut snap = vec![0u32; (layout.slot_bytes / 4) as usize];
        let mut statics = vec![0u32; (STATIC_BYTES / 4) as usize];
        // The engine checks the contract on the first frame, before any Welcome: header, statics
        // and one frame come from a placeholder world of the default mode (same arena, same caps).
        let mut writer = None;
        let mut writer_hz = 0;
        if let Some(wc) = online_world(1)
            && let Ok(w) = World::new(wc)
        {
            let mut wr = SnapshotWriter::new(&w, layout, &mut snap);
            wr.write(&w, &mut snap, NO_CULL, 0, 1);
            write_static(&w, 1, &mut statics);
            writer_hz = w.tick_hz();
            writer = Some(wr);
        }
        NetSim {
            session: ClientSession::new(cfg),
            inbox: vec![0; INBOX_BYTES as usize],
            input_words: vec![0; INPUT_STAGE as usize * CMD_WORDS],
            latched: InputFrame::default(),
            held_buttons: 0,
            pressed: 0,
            snap,
            writer,
            writer_hz,
            statics,
            static_version: 1,
            events: vec![0; EVENT_CAP as usize * EVENT_WORDS],
            event_count: 0,
            smooth: Smoother::default(),
            pose_at: (layout.pose_offset / 4) as usize,
        }
    }

    pub fn net_fingerprint_lo() -> u32 {
        net_fingerprint() as u32
    }

    pub fn net_fingerprint_hi() -> u32 {
        (net_fingerprint() >> 32) as u32
    }

    pub fn net_inbox_ptr(&self) -> u32 {
        ptr(&self.inbox)
    }

    pub fn net_inbox_cap(&self) -> u32 {
        INBOX_BYTES
    }

    /// The ticket bytes are in the inbox.
    pub fn net_hello(&mut self, len: u32, fingerprint_lo: u32, fingerprint_hi: u32, now_ms: f64) {
        let n = (len.min(INBOX_BYTES)) as usize;
        let fp = u64::from(fingerprint_lo) | (u64::from(fingerprint_hi) << 32);
        self.session.hello(&self.inbox[..n], fp, us(now_ms));
    }

    /// The message bytes are in the inbox. Returns the state code; a decode error is counted by
    /// the session (it requests a resync or closes).
    pub fn net_on_message(&mut self, len: u32, now_ms: f64) -> u32 {
        let n = (len.min(INBOX_BYTES)) as usize;
        if let Some(w) = self.session.world() {
            self.smooth.before(w);
        }
        let rollbacks = self.session.stats().rollbacks;
        let resyncs = self.session.stats().resyncs;
        let _ = self.session.on_message(&self.inbox[..n], us(now_ms));
        let s = self.session.stats();
        if s.resyncs != resyncs {
            self.smooth.clear();
        } else if s.rollbacks != rollbacks
            && let Some(w) = self.session.world()
        {
            self.smooth
                .after_rollback(w, usize::from(self.session.slot()));
        }
        self.session.state().code()
    }

    /// Runs the due predicted ticks with the latched input. Returns ticks stepped; the events
    /// are those of the last stepped tick.
    pub fn net_advance(&mut self, now_ms: f64) -> u32 {
        let sent = self.session.input_tick();
        let stepped = self.session.advance(us(now_ms), self.latched);
        self.smooth.decay(now_ms);
        // A press shorter than a tick stays latched until a tick's input has carried it (with
        // input delay that is before the tick runs); then only the held buttons remain.
        if self.session.input_tick() != sent {
            self.latched.buttons = self.held_buttons;
            self.pressed = 0;
        }
        self.event_count = 0;
        if stepped > 0
            && let Some(w) = self.session.world()
        {
            let evs = w.events();
            let n = evs.len().min(EVENT_CAP as usize);
            for (i, e) in evs[..n].iter().enumerate() {
                let at = i * EVENT_WORDS;
                self.events[at] = e.kind;
                self.events[at + 1] = e.tick;
                self.events[at + 2] = e.x.to_bits();
                self.events[at + 3] = e.y.to_bits();
                self.events[at + 4] = e.a;
                self.events[at + 5] = e.b;
            }
            self.event_count = n as u32;
        }
        stepped
    }

    pub fn net_outbox_ptr(&self) -> u32 {
        ptr(self.session.outgoing())
    }

    pub fn net_outbox_len(&self) -> u32 {
        self.session.outgoing().len() as u32
    }

    pub fn net_outbox_clear(&mut self) {
        self.session.clear_outgoing();
    }

    pub fn net_next_wakeup_ms(&self) -> f64 {
        self.session.next_wakeup_us() as f64 / 1000.0
    }

    pub fn net_stats_ptr(&self) -> u32 {
        self.session.stats() as *const _ as usize as u32
    }

    pub fn net_state(&self) -> u32 {
        self.session.state().code()
    }

    pub fn net_slot(&self) -> u32 {
        u32::from(self.session.slot())
    }

    // ---- The `Sim` surface the engine's SimRunner uses ----

    pub fn input_ptr(&self) -> u32 {
        ptr(&self.input_words)
    }

    pub fn input_cap(&self) -> u32 {
        INPUT_STAGE
    }

    /// Latches the newest `Input` command of the `n` staged ones (buttons OR-ed); other commands
    /// are the server's business.
    pub fn push_inputs(&mut self, n: u32) {
        let n = n.min(INPUT_STAGE) as usize;
        for c in self.input_words[..n * CMD_WORDS].as_chunks::<CMD_WORDS>().0 {
            let cmd = Command {
                head: c[0],
                buttons: c[1],
                move_xy: c[2],
                aim: c[3],
            };
            if cmd.kind() == Some(CommandKind::Input) {
                let f = InputFrame::from_command(&cmd);
                self.held_buttons = f.buttons;
                self.pressed |= f.buttons;
                self.latched = InputFrame {
                    buttons: self.pressed,
                    ..f
                };
            }
        }
    }

    /// No-op: the `Sim` surface for the engine's runner; online ticks run in `net_advance`.
    pub fn step(&mut self) {}

    /// Packs the predicted world, or the replica in a state-sync match (nothing before `Running`: the slot keeps its last image). The
    /// static region stays at version 1: the arena is the same in every online mode.
    pub fn write_snapshot(&mut self, cam_x: f32, cam_y: f32, half_w: f32, half_h: f32, flags: u32) {
        let cull = CullRect {
            cx: cam_x,
            cy: cam_y,
            half_w,
            half_h,
        };
        if self.session.replica().is_some() {
            self.write_replica(cull, flags);
            return;
        }
        let Some(world) = self.session.world() else {
            return;
        };
        if self.writer.is_none() || self.writer_hz != world.tick_hz() {
            let layout = slot_layout(MAX_PLAYERS + PROJECTILE_CAP);
            self.writer = Some(SnapshotWriter::new(world, layout, &mut self.snap));
            self.writer_hz = world.tick_hz();
        }
        if let Some(wr) = self.writer.as_mut() {
            wr.write(world, &mut self.snap, cull, flags, self.static_version);
            self.smooth.apply(world, &mut self.snap, self.pose_at);
        }
    }

    pub fn snapshot_ptr(&self) -> u32 {
        ptr(&self.snap)
    }

    pub fn snapshot_len(&self) -> u32 {
        (self.snap.len() * 4) as u32
    }

    pub fn static_ptr(&self) -> u32 {
        ptr(&self.statics)
    }

    pub fn static_len(&self) -> u32 {
        STATIC_BYTES
    }

    pub fn static_version(&self) -> u32 {
        self.static_version
    }

    pub fn events_ptr(&self) -> u32 {
        ptr(&self.events)
    }

    pub fn event_count(&self) -> u32 {
        self.event_count
    }

    /// The predicted tick.
    pub fn tick(&self) -> u32 {
        self.session.predicted_tick()
    }

    pub fn state_hash_lo(&self) -> u32 {
        self.session.world().map_or(0, |w| w.state_hash() as u32)
    }

    pub fn state_hash_hi(&self) -> u32 {
        self.session
            .world()
            .map_or(0, |w| (w.state_hash() >> 32) as u32)
    }

    /// Desyncs this session saw (agent debug, `docs/debug.md`); 0: the `desync_*` calls are empty.
    pub fn desync_count(&self) -> u32 {
        self.session.desync().count
    }

    pub fn desync_tick(&self) -> u32 {
        self.session.desync().tick
    }

    /// Hex, 16 digits.
    pub fn desync_client_hash(&self) -> String {
        format!("{:016x}", self.session.desync().client_hash)
    }

    /// Hex, 16 digits.
    pub fn desync_server_hash(&self) -> String {
        format!("{:016x}", self.session.desync().server_hash)
    }

    /// The client's `save_into` state after `desync_tick` (a copy).
    pub fn desync_state(&self) -> Vec<u8> {
        self.session.desync().state.clone()
    }

    /// Forces a desync (agent debug): the next checked hash differs. False before the first state.
    pub fn debug_nudge(&mut self) -> bool {
        self.session.debug_nudge()
    }
}
