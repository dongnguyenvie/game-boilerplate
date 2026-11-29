//! The sim in the browser: `World` + input merge + snapshot packing behind wasm-bindgen
//! (docs/specs/client.md §7). JS reads and writes wasm memory through the `*_ptr` addresses; no
//! `unsafe` here, the pointers are plain pointer-to-int casts.

// SoA packing indexes several parallel arrays with one entity index.
#![allow(clippy::needless_range_loop)]

mod merge;
#[cfg(feature = "net")]
mod net;
#[cfg(feature = "net")]
mod smooth;
mod snapshot;
mod statics;

use rb_sim_contract::{Command, EVENT_CAP, Event, Layout, MAX_PLAYERS, registry, slot_layout};
use rb_sim_world::{World, WorldConfig};
use wasm_bindgen::prelude::*;

pub use merge::{InputMerger, SYSTEM_CAP};
#[cfg(feature = "net")]
pub use net::{INBOX_BYTES, NetSim};
pub use snapshot::{CullRect, SnapshotWriter};
pub use statics::{STATIC_BYTES, write_static};

/// Commands JS may stage per `push_inputs` call (the input ring's size).
pub const INPUT_STAGE: u32 = 256;
const CMD_WORDS: usize = Command::WORDS as usize;
const EVENT_WORDS: usize = Event::WORDS as usize;

#[wasm_bindgen]
pub struct Sim {
    world: World,
    merger: InputMerger,
    /// The merged commands of this tick.
    cmds: Vec<Command>,
    /// JS writes raw command words here.
    input_words: Vec<u32>,
    /// The whole slot image; its pointer never changes.
    snap: Vec<u32>,
    statics: Vec<u32>,
    static_version: u32,
    /// This tick's events, as words.
    events: Vec<u32>,
    event_count: u32,
    writer: SnapshotWriter,
}

impl Sim {
    /// The native constructor (tests, tools); the JS one maps the error to a `JsError`.
    pub fn with_config(cfg: WorldConfig) -> Result<Sim, rb_sim_world::WorldError> {
        let world = World::new(cfg)?;
        let cap = MAX_PLAYERS + world.projectiles().cap + world.decos().count;
        let layout = slot_layout(cap);
        let mut snap = vec![0u32; (layout.slot_bytes / 4) as usize];
        let writer = SnapshotWriter::new(&world, layout, &mut snap);
        let mut statics = vec![0u32; (STATIC_BYTES / 4) as usize];
        let static_version = 1;
        write_static(&world, static_version, &mut statics);
        Ok(Sim {
            world,
            merger: InputMerger::default(),
            cmds: Vec::with_capacity(SYSTEM_CAP + MAX_PLAYERS as usize),
            input_words: vec![0; INPUT_STAGE as usize * CMD_WORDS],
            snap,
            statics,
            static_version,
            events: vec![0; EVENT_CAP as usize * EVENT_WORDS],
            event_count: 0,
            writer,
        })
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn snapshot(&self) -> &[u32] {
        &self.snap
    }
}

fn ptr<T>(v: &[T]) -> u32 {
    v.as_ptr() as usize as u32
}

#[wasm_bindgen]
impl Sim {
    #[wasm_bindgen(constructor)]
    pub fn new(
        seed_lo: u32,
        seed_hi: u32,
        tick_hz: u32,
        deco_count: u32,
        bot_mask: u32,
    ) -> Result<Sim, JsError> {
        let cfg = WorldConfig {
            seed: u64::from(seed_lo) | (u64::from(seed_hi) << 32),
            tick_hz,
            deco_count,
            bot_mask: bot_mask as u8,
            ..WorldConfig::default()
        };
        Sim::with_config(cfg).map_err(|e| JsError::new(&e.to_string()))
    }

    /// Byte address of the input staging words in wasm memory.
    pub fn input_ptr(&self) -> u32 {
        ptr(&self.input_words)
    }

    /// Commands that fit in the staging area.
    pub fn input_cap(&self) -> u32 {
        INPUT_STAGE
    }

    /// Reads `n` commands JS wrote at `input_ptr` into the merger. More than `input_cap` is clamped.
    pub fn push_inputs(&mut self, n: u32) {
        let n = n.min(INPUT_STAGE) as usize;
        for c in self.input_words[..n * CMD_WORDS].as_chunks::<CMD_WORDS>().0 {
            self.merger.push(Command {
                head: c[0],
                buttons: c[1],
                move_xy: c[2],
                aim: c[3],
            });
        }
    }

    /// Merged commands → `apply` → `tick` → this tick's events into `events`.
    pub fn step(&mut self) {
        self.merger.drain(&mut self.cmds);
        self.world.apply(&self.cmds);
        self.world.tick();
        let evs = self.world.events();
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

    /// Culls with the camera rect (world units, the caller adds the margin) and packs the slot image.
    pub fn write_snapshot(&mut self, cam_x: f32, cam_y: f32, half_w: f32, half_h: f32, flags: u32) {
        let cull = CullRect {
            cx: cam_x,
            cy: cam_y,
            half_w,
            half_h,
        };
        self.writer.write(
            &self.world,
            &mut self.snap,
            cull,
            flags,
            self.static_version,
        );
    }

    pub fn snapshot_ptr(&self) -> u32 {
        ptr(&self.snap)
    }

    /// Bytes: the slot's `slot_bytes`.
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

    pub fn tick(&self) -> u32 {
        self.world.tick_count()
    }

    pub fn state_hash_lo(&self) -> u32 {
        self.world.state_hash() as u32
    }

    pub fn state_hash_hi(&self) -> u32 {
        (self.world.state_hash() >> 32) as u32
    }
}

/// Field-by-field difference of two `save_into` states as text, one line per word
/// (`rb_sim_world::state_diff`, `docs/debug.md`).
#[wasm_bindgen]
pub fn state_diff(a: &[u8], b: &[u8]) -> String {
    match rb_sim_world::state_diff(a, b) {
        Ok(d) => d.to_string(),
        Err(e) => format!("error: {e:?}\n"),
    }
}

#[wasm_bindgen]
pub fn contract_version() -> u32 {
    registry::RENDER_CONTRACT_VERSION
}

#[wasm_bindgen]
pub fn contract_fingerprint_lo() -> u32 {
    registry::fingerprint_lo()
}

#[wasm_bindgen]
pub fn contract_fingerprint_hi() -> u32 {
    registry::fingerprint_hi()
}

#[wasm_bindgen]
pub fn wasm_memory() -> JsValue {
    wasm_bindgen::memory()
}

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
}
