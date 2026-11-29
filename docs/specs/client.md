# Client design spec: M1, M2, M2b, M3

Implementation-ready design for the client side of `docs/web-game-boilerplate.md` (v4): the shared sim
crates, `bins/wasm`, `@repo/contract`, `@repo/engine`, both renderers, the HUD and `pnpm gen renderer`.
Read `docs/worker-rules.md` first. Deviations from v4 are listed in §0.3 and logged in `docs/decisions.md`.

- **Scope rows.** M1 = sim contract, codegen, world (arena + 50k decorations), lints. M2 = `bins/wasm`,
  engine tier A + 4-slot ring, renderer-three, web wiring. **M2b** = renderer-pixi and
  `pnpm gen renderer --keep` (worker rules: both renderers ship; v4 puts pixi in M9, this run pulls it
  forward). M3 = tier B, tier D, interpolation by `sim_time`, hidden tab, HUD.
- **Out of scope:** netcode (`rb_sim_netcode`), server crates, WebGPU storage-buffer path (M8), GPU-side prev
  (M8), checkpoint/save codec (M7/M10), tier C, gamepad (M9; the action map is ready for it). Touch was added later (§9.5).
- **Chunks** are in §13 (numbered, one PR-sized task each, with a suggested model and effort). Test and bench
  tickets are in §14. Implementation chunks write no tests and run no benches (worker rules).

---

## 0. Global rules for every chunk

### 0.1 Done

`pnpm check` green + builds: `cargo build` of touched crates, the wasm build once `bins/wasm` exists
(`pnpm --filter rust-api build:wasm`), `pnpm --filter web build`. Small compile-only checks are fine. No
`cargo test`, no Playwright, no benches.

### 0.2 Allocation and perf rules (apply everywhere below)

| Rule | Rust (sim, bins/wasm) | TS (engine, renderers, web) |
|---|---|---|
| Allocate | only in constructors (`World::new`, `Sim::new`, `init()`); every `Vec` gets its final capacity there | only in `init`/`create*`/`resize`; typed arrays, views, subarrays, scratch objects are made once |
| Hot path (tick, snapshot write, frame) | no `Vec::push` past capacity, no `Box`, no `String`, no `format!`, no iterator that collects | no `new`, no closures created per frame, no array/object literals, no `subarray()`, no `toString`/template strings, no `Array.prototype.map/filter`, no `for…of` over arrays (iterator objects), no destructuring of arrays |
| Iteration | index loops or `iter().zip()` over slices; `u32` stored, `usize` only as a local index | plain `for (let i = 0; i < n; i++)` |
| Errors in hot path | counters (`u32` saturating), never `Result` with heap payload | counters on a preallocated object |
| Accepted exceptions | none | tier B `postMessage` (message objects are unavoidable, §8.4); HUD string writes only when a value changes and via prebuilt string tables (§11); killfeed text on kill events |

Desktop budget (§14.1 of v4) split per component; each section below repeats its own line.

| Where | Budget (desktop, 50k deco) | Mobile mid (30 Hz tick) |
|---|---|---|
| `World::tick` native release | ≤ 1.5 ms | n/a |
| `World::tick` in wasm (worker) | ≤ 3 ms | ≤ 8 ms |
| `Sim::write_snapshot` (cull + pack) in wasm | ≤ 1 ms | ≤ 2.5 ms |
| Worker JS per tick (drain input, memcpy slot, events, publish) | ≤ 0.6 ms | ≤ 1.5 ms |
| **Worker total per tick** | **≤ 5 ms** (v4: ≤ 10) | **≤ 12 ms** (v4: ≤ 16) |
| Main: acquire pair | ≤ 0.05 ms | ≤ 0.1 ms |
| Main: renderer upload | ≤ 1 ms | ≤ 2 ms |
| Main: render submit | ≤ 4 ms | ≤ 8 ms |
| Main: input + camera + HUD (amortized) | ≤ 0.3 ms (HUD frame ≤ 1 ms) | ≤ 0.5 ms |
| **Main total** | **≤ 6 ms** | **≤ 11 ms** |
| Draw calls | three ≤ 12, pixi ≤ 8 | same |
| GC in steady state (tier A/D) | 0 allocations per frame | 0 |
| wasm (brotli) | < 300 KB expected, hard cap 1 MB | same |

### 0.3 Deviations from v4 (each one is in `docs/decisions.md`)

1. **Instances channel is two parallel blocks**, `pose[N]` (f32×4) and `meta[N]` (u32×4), indexed by the same
   stable slot, instead of one interleaved 8-word record. Same 32 bytes per instance. Reason: each block is a
   contiguous typed-array range, so the renderer uploads with one native `set`/`bufferSubData` per block
   instead of a 50k-iteration JS de-interleave loop (main budget ≤ 1 ms).
2. **Layer order comes from fixed slot ranges**, not a per-tick sort: ranges are ordered
   `players | projectiles | deco by kind`, and renderers draw one mesh per range in layer order. A sort would
   break stable slot indices (§5.2 of v4).
3. **`seq_end` is the last word of the slot**, not in the header, so it is written after the body.
4. **Slot ring has a `writing` claim word** besides `latest` and `held` (Dekker handshake, §8.2). Without it,
   a reader can start holding a slot the writer already picked.
5. **Events use an SPSC event ring** in the SAB (tier A/D) instead of a per-slot block: the reader skips slots
   when frames drop, and one-shot events must not be lost. Tier B carries each tick's events in its frame.
6. **Static channel is its own SAB region**, written once per `static_version`, not part of every slot.
7. **Renderers are workspace packages** `packages/renderer-three` (`@repo/renderer-three`) and
   `packages/renderer-pixi` (`@repo/renderer-pixi`), not `templates/` + a generated `packages/renderer`
   (worker rules: both ship and both are type-checked; `pnpm gen renderer --keep` removes one).
8. **`ts-rs` is not used in M1–M3.** `Command` is a byte layout in the input ring, so it uses the same derive as
   the render contract. ts-rs comes back with postcard control messages (M5).
9. **New bin `rb_bin_contract_gen`** (`crates/bins/contract_gen`) writes the TS and the fingerprint file.
   A proc-macro must not write files, and `rb_bin_cli` may not depend on sim (check-structure).
10. **No `vite-plugin-wasm`**: wasm-bindgen `--target web` loads the `.wasm` by URL, which Vite handles.
11. **wasm rustflags in `apps/rust-api/.cargo/config.toml`** (`+simd128`, `--max-memory`) instead of a
    `RUSTFLAGS` env var, so clippy wasm32 and the build share artifacts. Autovectorized f32 code is lane-wise
    IEEE and Rust never contracts to FMA, so `+simd128` does not break determinism; glam is not used.
12. **`World::tick()` takes no `dt`**: dt is fixed from `WorldConfig::tick_hz` (§8 of v4 "fixed dt").
13. **TS interpolates on `tick` (u32) × `1/tick_hz` in f64.** `header.sim_time` (f32) is kept for debug only:
    f32 seconds lose tick precision after ~24 h.
14. **HUD is vanilla DOM** (v4 open question 3) in `apps/web/src/features/hud`.

---

## 1. Shared numbers

| Constant | Value | Where |
|---|---|---|
| `MAX_PLAYERS` | 8 | `rb_sim_contract` |
| `PROJECTILE_CAP` | 256 (8 players × 8 shots/s × 1 s life = 64, ×4 headroom) | `WorldConfig` default |
| `DECO_CAP_MAX` | 65 536; default `deco_count` 50 000 | `WorldConfig` |
| `instance_cap` | `MAX_PLAYERS + projectile_cap + deco_count` (50 264 by default) | header |
| Slot ranges | players `[0, 8)`, projectiles `[8, 8+pcap)`, deco `[8+pcap, cap)` split per deco kind | static channel |
| tick_hz | 60 (desktop), 30 allowed | `WorldConfig` |
| Arena | square, `half = 50.0` world units (1 unit = 1 m); +4 pillars | static channel |
| Input ring | 256 commands × 16 B | SAB |
| Event ring | 1024 events × 24 B | SAB |
| Slot count | 4 | SAB |
| Tier B pool | 6 buffers | worker |
| Slot size (default) | 64 + 50 264 × 32 + 288 + 4 → rounded up to 64 B ≈ 1.61 MB | header `slot_bytes` |

---

## 2. `rb_sim_math` (kernel math wrapper) and determinism lints

### 2.1 Files

```
crates/sim/math/Cargo.toml        dep: libm (workspace, exact pin)
crates/sim/math/src/lib.rs        pub use of the modules below, #![no_std] not required
crates/sim/math/src/trig.rs       sin, cos, sin_cos, tan, atan2, asin, acos, atan
crates/sim/math/src/exp.rs        exp, ln, powf, exp2, log2
crates/sim/math/src/angle.rs      wrap_angle, angle_diff, quantize/dequantize angle
crates/sim/math/src/vec2.rs       len2, normalize_or_zero, dist2, clamp
crates/sim/clippy.toml            extended ban list (2.3)
```

Add `libm = "=0.2.x"` (exact current) to `[workspace.dependencies]`.

### 2.2 Public API

```rust
pub const PI: f32 = core::f32::consts::PI;
pub const TAU: f32 = core::f32::consts::TAU;

#[inline] pub fn sin(x: f32) -> f32            // libm::sinf
#[inline] pub fn cos(x: f32) -> f32            // libm::cosf
#[inline] pub fn sin_cos(x: f32) -> (f32, f32) // libm::sincosf
#[inline] pub fn tan(x: f32) -> f32
#[inline] pub fn atan2(y: f32, x: f32) -> f32
#[inline] pub fn asin(x: f32) -> f32; pub fn acos(x: f32) -> f32; pub fn atan(x: f32) -> f32
#[inline] pub fn exp(x: f32) -> f32; pub fn ln(x: f32) -> f32; pub fn powf(x: f32, y: f32) -> f32
#[inline] pub fn exp2(x: f32) -> f32; pub fn log2(x: f32) -> f32
#[inline] pub fn sqrt(x: f32) -> f32           // core f32::sqrt (IEEE exact), re-exported for one import path

/// Wrap into (-PI, PI]. Uses `rem_euclid` (fmod is exact in IEEE, so it is deterministic).
pub fn wrap_angle(a: f32) -> f32
/// Shortest signed difference b - a, in (-PI, PI].
pub fn angle_diff(a: f32, b: f32) -> f32
/// u16 turn fraction <-> radians: q * (TAU / 65536.0).
pub fn angle_from_u16(q: u16) -> f32
pub fn angle_to_u16(a: f32) -> u16            // wrap to [0, TAU) then (a * 65536/TAU) as u32 & 0xFFFF
pub fn len2(x: f32, y: f32) -> f32            // x*x + y*y, never mul_add
pub fn normalize_or_zero(x: f32, y: f32) -> (f32, f32)
pub fn dist2(ax: f32, ay: f32, bx: f32, by: f32) -> f32
pub fn clampf(v: f32, lo: f32, hi: f32) -> f32 // explicit compares (f32::clamp panics on NaN bounds)
/// NaN -> 0x7fc0_0000, everything else to_bits(). Used by every state hash.
pub fn canonical_bits(v: f32) -> u32
```

Allocation: none, all `#[inline]` pure functions. Perf: libm `sinf` ≈ 15–25 ns native; the world calls it
≤ 1 per decoration per tick (§4.6).

### 2.3 Determinism lints

- `crates/sim/clippy.toml` `disallowed-methods`, add to the existing list: the `f64` twin of every banned `f32`
  method, and for both: `asin`, `acos`, `atan`, `sinh`, `cosh`, `tanh`, `exp2`, `exp_m1`, `ln_1p`, `log`,
  `log2`, `log10`, `cbrt`, `hypot`, `powi` (LLVM may lower `powi` differently per target). Reason text:
  `"use rb_sim_math::<name> (ADR-0003)"`. `rb_sim_math` itself calls `libm::*`, so it needs no `allow`.
- check-structure (`tools/check_structure/check-structure.mjs`) new source rule for `sim` crates other than
  `math`: inside `struct … { … }` blocks of `crates/sim/{world,contract}/src/**`, a field whose type contains
  `usize` or `isize` fails with `"no usize/isize in sim state (wasm32 vs 64-bit, §8)"`. Track blocks with a
  brace counter that starts at a line matching `^\s*(pub(\(crate\))?\s+)?struct\s`.
- check-structure: `rb_sim_world` must not name `f32::mul_add`/`f64::mul_add` (cheap text check backing clippy).
- Overflow: all counters in sim state use `wrapping_add`/`saturating_sub` explicitly, so dev
  (`overflow-checks = true`) and release (`false`) behave the same.
- Add `SIM_EXTERNAL_ALLOWED` unchanged (libm is already there). Add the new bin to `GAME_BINS` (§5.1).

---

## 3. `rb_sim_rng`

### 3.1 Files

```
crates/sim/rng/src/lib.rs     Pcg32 + helpers, no deps
```

### 3.2 API

```rust
/// PCG-XSH-RR 32 (64-bit state, 64-bit odd increment). State is plain data: checkpoints copy it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcg32 { state: u64, inc: u64 }

impl Pcg32 {
    pub const fn new(seed: u64, stream: u64) -> Self;   // standard PCG seeding: inc = (stream << 1) | 1
    pub fn next_u32(&mut self) -> u32;                   // wrapping_mul / wrapping_add only
    pub fn next_f32(&mut self) -> f32;                   // (next_u32() >> 8) as f32 * (1.0 / 16_777_216.0): exact, in [0, 1)
    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32;// lo + (hi - lo) * next_f32()
    pub fn below(&mut self, n: u32) -> u32;              // ((next_u32() as u64 * n as u64) >> 32) as u32; n > 0
    pub fn state(&self) -> [u32; 4];                     // for hash and checkpoint
    pub fn from_state(s: [u32; 4]) -> Self;
}

/// Stream ids used by the world (each rule draws from its own stream, so changing bots does not move deco).
pub mod stream { pub const WORLD_INIT: u64 = 1; pub const RESPAWN: u64 = 2; pub const BOTS: u64 = 3; }
```

Allocation: none. Perf: < 2 ns per draw.

---

## 4. `rb_sim_contract` and `rb_sim_contract_derive`

### 4.1 Files

```
crates/sim/contract_derive/Cargo.toml   proc-macro = true; deps: proc-macro2, quote, syn (workspace pins)
crates/sim/contract_derive/src/lib.rs   #[proc_macro_derive(Layout)], #[proc_macro_derive(ContractEnum)]
crates/sim/contract_derive/src/layout.rs
crates/sim/contract_derive/src/enums.rs
crates/sim/contract/Cargo.toml          deps: rb_sim_contract_derive
crates/sim/contract/contract.fingerprint  COMMITTED (format 4.6)
crates/sim/contract/src/lib.rs          `extern crate self as rb_sim_contract;` + re-exports
crates/sim/contract/src/layout.rs       Layout/ContractEnum traits, FieldDesc, FieldTy, const fnv helpers
crates/sim/contract/src/frame.rs        FrameHeader, Pose, Meta, StatsHead, PlayerStats, Trailer
crates/sim/contract/src/events.rs       Event, EventKind
crates/sim/contract/src/command.rs      Command, CommandKind, buttons, pack/unpack
crates/sim/contract/src/statics.rs      StaticHeader, Wall, SpawnPoint, RangeDesc
crates/sim/contract/src/kinds.rs        Kind (entity kinds), flags consts
crates/sim/contract/src/registry.rs     REGISTRY, CONTRACT_FINGERPRINT, RENDER_CONTRACT_VERSION
```

### 4.2 Traits and descriptors (`layout.rs`)

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldTy { U32, I32, F32 }

#[derive(Clone, Copy, Debug)]
pub struct FieldDesc { pub name: &'static str, pub ty: FieldTy, pub offset: u32 }

pub trait Layout: Copy + Default + 'static {
    const NAME: &'static str;
    const SIZE: u32;                       // bytes, multiple of 4
    const WORDS: u32;                      // SIZE / 4
    const FIELDS: &'static [FieldDesc];
    const FINGERPRINT: u64;
}

#[derive(Clone, Copy, Debug)]
pub struct VariantDesc { pub name: &'static str, pub value: u32 }

pub trait ContractEnum: Copy + 'static {
    const NAME: &'static str;
    const VARIANTS: &'static [VariantDesc];
    const FINGERPRINT: u64;
    fn from_u32(v: u32) -> Option<Self>;
    fn to_u32(self) -> u32;
}

#[derive(Clone, Copy, Debug)]
pub struct ConstDesc { pub name: &'static str, pub value: u32 }

// const FNV-1a 64 helpers, used by derive output and the registry.
pub const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
pub const fn fnv_bytes(h: u64, b: &[u8]) -> u64;       // while loop, wrapping_mul by 0x100_0000_01b3
pub const fn fnv_u32(h: u64, v: u32) -> u64;           // the 4 LE bytes
pub const fn struct_fingerprint(name: &str, size: u32, fields: &[FieldDesc]) -> u64;
//   h = fnv_bytes(OFFSET, "struct"); h = fnv_bytes(h, name); h = fnv_u32(h, size);
//   per field: fnv_bytes(name) ; fnv_u32(ty as u32) ; fnv_u32(offset)
pub const fn enum_fingerprint(name: &str, v: &[VariantDesc]) -> u64;
pub const fn consts_fingerprint(c: &[ConstDesc]) -> u64;
pub const fn combine(parts: &[u64]) -> u64;            // fnv_u32 of lo/hi of each part, in order
```

### 4.3 Derive output (exact shape)

Input:

```rust
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct Pose { pub x: f32, pub y: f32, pub z: f32, pub rot: f32 }
```

`#[derive(Layout)]` expands to:

```rust
impl ::rb_sim_contract::layout::Layout for Pose {
    const NAME: &'static str = "Pose";
    const SIZE: u32 = ::core::mem::size_of::<Pose>() as u32;
    const WORDS: u32 = Self::SIZE / 4;
    const FIELDS: &'static [::rb_sim_contract::layout::FieldDesc] = &[
        ::rb_sim_contract::layout::FieldDesc { name: "x", ty: ::rb_sim_contract::layout::FieldTy::F32,
            offset: ::core::mem::offset_of!(Pose, x) as u32 },
        // … one per field, in declaration order
    ];
    const FINGERPRINT: u64 =
        ::rb_sim_contract::layout::struct_fingerprint(Self::NAME, Self::SIZE, Self::FIELDS);
}
const _: () = {
    assert!(::core::mem::size_of::<Pose>() == 4 * 4, "Pose: every field is 4 bytes, no padding");
    assert!(::core::mem::align_of::<Pose>() == 4);
};
```

Macro-time validation (each a `compile_error!` with the field span):
- the struct has `#[repr(C)]` and named fields, no generics, no lifetimes;
- every field type is exactly `u32`, `i32` or `f32` (a path of one ident);
- the `size_of == 4 × field count` assert above catches padding.

`#[derive(ContractEnum)]` on a fieldless `#[repr(u32)]` enum where every variant has an explicit
discriminant literal: emits `NAME`, `VARIANTS`, `FINGERPRINT` (`enum_fingerprint`), `from_u32` (a `match`),
`to_u32` (`self as u32`). Missing `repr(u32)` or a non-literal discriminant → `compile_error!`.

The derive paths use `::rb_sim_contract::…`; inside `rb_sim_contract` that resolves through
`extern crate self as rb_sim_contract;` in `lib.rs`.

### 4.4 Contract types

All `#[repr(C)] #[derive(Clone, Copy, Default, Debug, Layout)]`, all fields `pub`.

```rust
pub const RENDER_CONTRACT_VERSION: u32 = 1;   // defined in registry.rs, re-exported from lib.rs
pub const PROJECTILE_CAP: u32 = 256;          // default world capacity
pub const PROJECTILE_CAP_MAX: u32 = 4096;
pub const DECO_CAP_MAX: u32 = 65_536;
pub const EVENT_CAP: u32 = 256;               // events per tick
pub const MAX_PLAYERS: u32 = 8;
pub const SLOT_ALIGN: u32 = 64;

// ---- frame.rs: one snapshot slot = [FrameHeader][Pose; cap][Meta; cap][StatsHead][PlayerStats; 8][pad][Trailer]
pub struct FrameHeader {      // 16 words = 64 B, at byte 0 of a slot
    pub seq_begin: u32,       // written by the JS writer with Atomics (Rust leaves 0)
    pub contract_version: u32,
    pub fingerprint_lo: u32,
    pub fingerprint_hi: u32,
    pub tick: u32,
    pub sim_time: f32,        // debug only (deviation 13)
    pub tick_hz: u32,
    pub instance_cap: u32,
    pub visible_count: u32,
    pub pose_offset: u32,     // bytes from slot start
    pub meta_offset: u32,
    pub stats_offset: u32,
    pub static_version: u32,
    pub flags: u32,           // header_flags::*
    pub slot_bytes: u32,      // whole slot incl. trailer, multiple of SLOT_ALIGN
    pub reserved: u32,
}
pub struct Pose { pub x: f32, pub y: f32, pub z: f32, pub rot: f32 }      // sim x/y = ground plane, z = height
pub struct Meta { pub kind: u32, pub anim: u32, pub tint: u32, pub flags: u32 } // tint = 0xRRGGBBAA
pub struct StatsHead { pub entity_total: u32, pub projectile_count: u32, pub cmds_rejected: u32, pub events_dropped: u32 }
pub struct PlayerStats { pub hp: u32, pub kills: u32, pub deaths: u32, pub respawn_ticks: u32,
                         pub flags: u32 /* player_flags::* */, pub reserved0: u32, pub reserved1: u32, pub reserved2: u32 }
pub struct Trailer { pub seq_end: u32 }   // last 4 bytes of the slot (slot_bytes - 4)

pub mod meta_flags {               // Meta.flags
    pub const VISIBLE: u32 = 1 << 0;
    pub const TELEPORT: u32 = 1 << 1;   // set on the tick a slot jumps (spawn, respawn, reuse)
    pub const GEN_SHIFT: u32 = 16;      // bits 16..31: generation, wrapping u16, ++ on every TELEPORT
    pub const GEN_MASK: u32 = 0xFFFF_0000;
}
pub mod header_flags { pub const RESYNC: u32 = 1 << 0; pub const PAUSED: u32 = 1 << 1; }
pub mod player_flags { pub const CONNECTED: u32 = 1; pub const BOT: u32 = 2; pub const ALIVE: u32 = 4; pub const INVULN: u32 = 8; }

// ---- kinds.rs
#[repr(u32)] #[derive(ContractEnum)]
pub enum Kind { Player = 0, Projectile = 1, DecoRock = 2, DecoTree = 3, DecoCrate = 4, DecoCrystal = 5 }

// ---- events.rs (ring element, 6 words = 24 B)
pub struct Event { pub kind: u32, pub tick: u32, pub x: f32, pub y: f32, pub a: u32, pub b: u32 }
#[repr(u32)] #[derive(ContractEnum)]
pub enum EventKind { Fire = 1, Hit = 2, Kill = 3, Respawn = 4 }   // a = actor player, b = target player / hp

// ---- command.rs (input ring element, 4 words = 16 B)
pub struct Command {
    pub head: u32,     // bits 0..7 kind (CommandKind), bits 8..15 player, bits 16..31 reserved (0)
    pub buttons: u32,  // buttons::*
    pub move_xy: u32,  // bits 0..15 move_x as i16, bits 16..31 move_y as i16; ±32767 = ±1.0
    pub aim: u32,      // bits 0..15 angle as u16 turn fraction, bits 16..31 reserved
}
#[repr(u32)] #[derive(ContractEnum)]
pub enum CommandKind { Input = 1, Join = 2, Leave = 3 }
pub mod buttons { pub const FIRE: u32 = 1 << 0; }
impl Command {
    pub const fn input(player: u8, buttons: u32, mx: i16, my: i16, aim: u16) -> Self;
    pub const fn join(player: u8, bot: bool) -> Self;      // buttons bit 0 = bot
    pub const fn leave(player: u8) -> Self;
    pub fn kind(&self) -> Option<CommandKind>;
    pub fn player(&self) -> u8;
    pub fn move_q(&self) -> (i16, i16);
    pub fn aim_q(&self) -> u16;
}

// ---- statics.rs (static region)
pub struct StaticHeader { pub version: u32, pub arena_half: f32, pub wall_count: u32, pub spawn_count: u32,
                          pub range_count: u32, pub wall_offset: u32, pub spawn_offset: u32, pub range_offset: u32 }
pub struct Wall { pub min_x: f32, pub min_y: f32, pub max_x: f32, pub max_y: f32 }   // AABB, height is renderer's
pub struct SpawnPoint { pub x: f32, pub y: f32, pub rot: f32, pub reserved: u32 }
pub struct RangeDesc { pub kind: u32, pub start: u32, pub count: u32, pub reserved: u32 }
pub const STATIC_WALL_CAP: u32 = 16; pub const STATIC_SPAWN_CAP: u32 = 16; pub const STATIC_RANGE_CAP: u32 = 8;
```

### 4.5 Registry and fingerprint (`registry.rs`)

```rust
pub struct StructDesc { pub name: &'static str, pub size: u32, pub fields: &'static [FieldDesc], pub fingerprint: u64 }
pub struct EnumDesc   { pub name: &'static str, pub variants: &'static [VariantDesc], pub fingerprint: u64 }
pub struct Registry   { pub version: u32, pub structs: &'static [StructDesc], pub enums: &'static [EnumDesc],
                        pub consts: &'static [ConstDesc], pub fingerprint: u64 }

pub const fn struct_desc<T: Layout>() -> StructDesc;   // copies the associated consts
pub const fn enum_desc<T: ContractEnum>() -> EnumDesc;

/// An Event's `tick` is the tick count of the snapshot that first shows it. `a` is the actor (the shooter for
/// Hit and Kill, the player for Fire and Respawn); `b` is the target of Hit and Kill, else 0.
/// Every constant TS needs: meta_flags, header_flags, player_flags, buttons, caps, MAX_PLAYERS, SLOT_ALIGN.
pub const CONSTS: &[ConstDesc] = &[ ConstDesc { name: "META_VISIBLE", value: meta_flags::VISIBLE }, /* … */ ];

pub const REGISTRY: Registry = Registry {
    version: RENDER_CONTRACT_VERSION,
    structs: &[struct_desc::<FrameHeader>(), struct_desc::<Pose>(), struct_desc::<Meta>(), struct_desc::<StatsHead>(),
               struct_desc::<PlayerStats>(), struct_desc::<Trailer>(), struct_desc::<Event>(), struct_desc::<Command>(),
               struct_desc::<StaticHeader>(), struct_desc::<Wall>(), struct_desc::<SpawnPoint>(), struct_desc::<RangeDesc>()],
    enums: &[enum_desc::<Kind>(), enum_desc::<EventKind>(), enum_desc::<CommandKind>()],
    consts: CONSTS,
    fingerprint: CONTRACT_FINGERPRINT,
};
/// combine(version, every struct fp, every enum fp, consts fp), all at compile time.
pub const CONTRACT_FINGERPRINT: u64 = /* combine(&[...]) */;
pub const fn fingerprint_lo() -> u32; pub const fn fingerprint_hi() -> u32;

/// Slot layout for a given capacity: the only place offsets are computed. Used by bins/wasm (Rust) and
/// mirrored in TS only by reading the header (TS never recomputes it).
pub struct SlotLayout { pub instance_cap: u32, pub pose_offset: u32, pub meta_offset: u32, pub stats_offset: u32,
                        pub trailer_offset: u32, pub slot_bytes: u32 }
pub const fn slot_layout(instance_cap: u32) -> SlotLayout;
// pose = 64; meta = pose + cap*16; stats = meta + cap*16; stats bytes = 16 + 8*32 = 272;
// trailer = round_up(stats + 272 + 4, 64) - 4; slot_bytes = trailer + 4.
```

Order of `structs`/`enums`/`consts` is part of the fingerprint: append new items at the end.

### 4.6 `contract.fingerprint` file and rules

```
# generated by rb_bin_contract_gen; commit it. Bump RENDER_CONTRACT_VERSION when the layout changes.
version 1
fingerprint 0x0123456789abcdef
```

`check-contract` (in `gates:game` and `pnpm check`, as `pnpm generate:contract --check`):

| computed vs file | result |
|---|---|
| same fingerprint, same version | ok |
| fingerprint differs, same version | **fail**: `render contract layout changed: bump RENDER_CONTRACT_VERSION in crates/sim/contract/src/registry.rs, then pnpm generate:contract` |
| version higher than file | **fail**: `run pnpm generate:contract to record version N` |
| version lower than file | **fail**: `RENDER_CONTRACT_VERSION went backwards` |

### 4.7 Perf and allocation

Everything is `const`; zero runtime cost. `Command::*` accessors are shifts and masks.

---

## 5. `rb_bin_contract_gen` and `@repo/contract`

### 5.1 Rust bin

```
crates/bins/contract_gen/Cargo.toml   name = "rb_bin_contract_gen"; deps: rb_sim_contract
crates/bins/contract_gen/src/main.rs  arg parsing by hand (no clap): --out-ts <dir> --fingerprint <file> (--write | --check)
crates/bins/contract_gen/src/ts.rs    fn emit_layout_ts(r: &Registry) -> String
crates/bins/contract_gen/src/fp.rs    read/parse/write contract.fingerprint, the 4.6 rules
```

- check-structure: add `contract_gen: { to: ['sim'], deny: [...ASYNC, ...JSON_CRATES, ...WEB] }` to
  `GAME_BINS`.
- `--write` (default): writes `<out-ts>/layout.ts` and the fingerprint file, but refuses a changed layout under the same version or a lower version. `--check`: applies 4.6 and also writes
  `layout.ts` (it is gitignored, so writing it is always safe), exit 1 on a rule failure.
- Root `package.json`: `"generate:contract": "cargo run -q --manifest-path apps/rust-api/Cargo.toml -p rb_bin_contract_gen -- --out-ts packages/contract/src/gen --fingerprint apps/rust-api/crates/sim/contract/contract.fingerprint"`
  (write mode is the default, so the 4.6 messages' `pnpm generate:contract` records a new version;
  `pnpm generate:contract --check` is check mode, and the last of `--write`/`--check` wins);
  `"generate": "pnpm generate:contract"` (M2 appends `&& pnpm --filter rust-api build:wasm`).
- `scripts/check.mjs`: new first step `contract-gen` (scope web, runs before every `tsc` step; the `tsc`
  steps await it) that runs `generate:contract` with `--check`. It is a cargo run of a tiny crate (seconds,
  incremental after the first run). Its failure lines use the 4.6 messages.

### 5.2 Generated `packages/contract/src/gen/layout.ts` (gitignored)

Word indices, not byte offsets: every field is 4 bytes, so TS indexes `Uint32Array`/`Float32Array` directly.

```ts
// GENERATED by rb_bin_contract_gen. Do not edit. Source: apps/rust-api/crates/sim/contract.
export const RENDER_CONTRACT_VERSION = 1;
export const FINGERPRINT_LO = 0x89abcdef;  // u32 halves: no BigInt in hot code
export const FINGERPRINT_HI = 0x01234567;

export const FrameHeader = {
  WORDS: 16, SEQ_BEGIN: 0, CONTRACT_VERSION: 1, FINGERPRINT_LO: 2, FINGERPRINT_HI: 3, TICK: 4, SIM_TIME: 5,
  TICK_HZ: 6, INSTANCE_CAP: 7, VISIBLE_COUNT: 8, POSE_OFFSET: 9, META_OFFSET: 10, STATS_OFFSET: 11,
  STATIC_VERSION: 12, FLAGS: 13, SLOT_BYTES: 14, RESERVED: 15,
} as const;
export const Pose = { WORDS: 4, X: 0, Y: 1, Z: 2, ROT: 3 } as const;
export const Meta = { WORDS: 4, KIND: 0, ANIM: 1, TINT: 2, FLAGS: 3 } as const;
// … one object per struct in REGISTRY order, same pattern (StatsHead, PlayerStats, Trailer, Event, Command,
//   StaticHeader, Wall, SpawnPoint, RangeDesc)
export const Kind = { Player: 0, Projectile: 1, DecoRock: 2, DecoTree: 3, DecoCrate: 4, DecoCrystal: 5 } as const;
export type Kind = (typeof Kind)[keyof typeof Kind];
// … EventKind, CommandKind the same way
export const C = { META_VISIBLE: 1, META_TELEPORT: 2, META_GEN_SHIFT: 16, /* every ConstDesc */ } as const;
/** Field type per struct, for debug tooling only. */
export const FIELD_TYPES = { FrameHeader: 'uuuuufuuuuuuuuuu', Pose: 'ffff', /* … */ } as const;
```

The emitter sorts nothing: REGISTRY order. Output is deterministic (same bytes for the same registry), uses
two-space indent and single quotes so prettier leaves it alone (`packages/contract/src/gen` is also in
`.prettierignore` and ESLint ignores).

### 5.3 Hand-written `@repo/contract`

```
packages/contract/package.json      name @repo/contract, type module, exports { ".": "./src/index.ts" }, no deps
packages/contract/tsconfig.json     strict, noUncheckedIndexedAccess, lib es2022 + dom
packages/contract/src/index.ts      export * from './gen/layout'; export * from './frame-view'; …
packages/contract/src/frame-view.ts
packages/contract/src/static-view.ts
packages/contract/src/event-view.ts
packages/contract/src/command.ts    packCommand*, the TS twin of Command::input/join/leave
.gitignore                          packages/contract/src/gen/
```

```ts
/** Read-only view of one snapshot slot. Made once per slot (or per tier-B buffer) at init; never per frame. */
export class FrameView {
  readonly u32: Uint32Array;          // whole slot
  readonly f32: Float32Array;         // whole slot, same bytes
  readonly pose: Float32Array;        // cap*4 floats, subarray made in the constructor
  readonly meta: Uint32Array;         // cap*4 words
  readonly instanceCap: number;
  readonly byteOffset: number;        // of the slot in its buffer
  /** The slot header must already be filled: capacity and block offsets are read from it. */
  constructor(buffer: ArrayBufferLike, byteOffset: number, slotBytes: number);
  get tick(): number;                 // u32[TICK]
  get flags(): number;
  get staticVersion(): number;
  get visibleCount(): number;
  statsHeadWord(i: number): number;   // StatsHead word i
  player(p: number, word: number): number; // PlayerStats[p] word
  /** Throws ContractMismatch with both versions and fingerprints. Called once per slot at init and on the first frame. */
  assertContract(): void;
}
export class ContractMismatch extends Error { readonly wasm: { version: number; lo: number; hi: number }; }

export class StaticView {
  constructor(buffer: ArrayBufferLike, byteOffset: number, byteLength: number);
  readonly version: number; readonly arenaHalf: number;
  readonly wallCount: number; wall(i: number, out: Float32Array /* len 4 */): void;
  readonly spawnCount: number;
  readonly rangeCount: number; range(i: number, out: Uint32Array /* kind,start,count */): void;
}

/** Cursor over the SAB event ring (tier A/D) or one tier-B frame's events. */
export interface EventCursor {
  /** Copies the next event into `out` (Event.WORDS u32; floats read through `outF32`). false when empty. */
  next(out: Uint32Array, outF32: Float32Array): boolean;
}

export function packInput(out: Uint32Array, at: number, player: number, buttons: number,
                          moveX: number /* -1..1 */, moveY: number, aimRad: number): void;
export function packJoin(out: Uint32Array, at: number, player: number, bot: boolean): void;
export function packLeave(out: Uint32Array, at: number, player: number): void;
// move: Math.round(clamp(v,-1,1) * 32767) & 0xFFFF; aim: Math.round(wrap01(aimRad / TAU) * 65536) & 0xFFFF
```

Allocation: constructors only. Perf: getters are one typed-array read.

---

## 6. `rb_sim_world`

### 6.1 Files

```
crates/sim/world/Cargo.toml          deps: rb_sim_math, rb_sim_rng, rb_sim_contract
crates/sim/world/src/lib.rs          pub use World, WorldConfig, ReadView types
crates/sim/world/src/config.rs       WorldConfig, Tuning (rule constants in seconds -> ticks)
crates/sim/world/src/arena.rs        ArenaMap: walls, spawns (built from config, also feeds the static channel)
crates/sim/world/src/state/players.rs    Players SoA
crates/sim/world/src/state/projectiles.rs Projectiles SoA + free stack
crates/sim/world/src/state/decos.rs      Decos SoA + kind ranges
crates/sim/world/src/state/events.rs     EventBuf (fixed capacity, cleared each tick)
crates/sim/world/src/systems/input.rs    apply(): validate + latch commands
crates/sim/world/src/systems/bots.rs
crates/sim/world/src/systems/movement.rs players move + wall collide
crates/sim/world/src/systems/fire.rs
crates/sim/world/src/systems/projectiles.rs
crates/sim/world/src/systems/hits.rs
crates/sim/world/src/systems/respawn.rs
crates/sim/world/src/systems/decos.rs
crates/sim/world/src/hash.rs         StateHasher (word-wise FNV-1a 64) + World::state_hash
crates/sim/world/src/world.rs        World: new, apply, tick, state walk, copy_from, read accessors
crates/sim/world/src/checkpoint.rs   state_size_max, save_into, load (server.md §2, chunk C0)
```

`pnpm gen system <name>` (M10) will add files under `systems/`; keep one system per file with the signature
`pub(crate) fn run(w: &mut WorldParts, …)` so it is mechanical.

### 6.2 Config

```rust
pub struct WorldConfig {
    pub seed: u64,
    pub tick_hz: u32,          // 30 or 60; anything else -> WorldError::TickHz
    pub deco_count: u32,       // <= DECO_CAP_MAX
    pub projectile_cap: u32,   // default 256, 1..=4096
    pub bot_mask: u8,          // bit i: player i is a bot. Local demo: 0b1111_1110. Online: the match's bots (server.md D11)
    pub connected_mask: u8,    // players present at tick 0. Local demo: 0xFF
}
impl Default for WorldConfig { /* seed 1, 60 Hz, 50_000, 256, 0xFE, 0xFF */ }
pub enum WorldError { TickHz(u32), DecoCount(u32), ProjectileCap(u32) }

/// Rule constants. Seconds are converted to ticks once in World::new (round half up, min 1).
pub struct Tuning {
    pub player_radius: f32,     // 0.5
    pub player_speed: f32,      // 6.0 u/s
    pub hp_max: u32,            // 100
    pub fire_interval_s: f32,   // 0.125
    pub projectile_speed: f32,  // 20.0 u/s
    pub projectile_radius: f32, // 0.15
    pub projectile_life_s: f32, // 1.0
    pub damage: u32,            // 25
    pub respawn_s: f32,         // 2.0
    pub invuln_s: f32,          // 1.0
    pub bot_retarget_s: f32,    // 0.5
    pub bot_wander_s: (f32, f32), // (1.0, 2.0)
    pub bot_fire_range: f32,    // 15.0
    pub bot_aim_error: f32,     // 0.15 rad
}
pub const TUNING: Tuning = Tuning { /* the values above */ };
```

`dt = 1.0f32 / tick_hz as f32` computed once and stored; every system uses `self.dt`.

### 6.3 SoA layout

All arrays sized in `World::new` and never resized. Field types are `u32`/`i32`/`f32`/`u16`/`u8`, never `usize`.

```rust
pub struct Players {                    // fixed MAX_PLAYERS = 8, plain arrays
    pub x: [f32; 8], pub y: [f32; 8], pub vx: [f32; 8], pub vy: [f32; 8],
    pub aim: [f32; 8],                  // radians, from the latched command
    pub hp: [u32; 8],
    pub flags: [u32; 8],                // player_flags::*
    pub cooldown: [u32; 8],             // ticks until next shot
    pub respawn: [u32; 8],              // ticks until respawn (dead only)
    pub invuln: [u32; 8],               // ticks of invulnerability left
    pub kills: [u32; 8], pub deaths: [u32; 8],
    pub generation: [u16; 8],           // ++ on every spawn (TELEPORT); `gen` is reserved in Rust 2024
    pub teleport: u8,                   // bitmask: TELEPORT this tick
    pub(crate) joined: u8,              // spawned by apply(); the prologue moves it into teleport
    pub input: [Command; 8],            // latched; persists until a newer Input command
    pub bot_timer: [u32; 8], pub bot_target: [u8; 8], pub bot_wx: [f32; 8], pub bot_wy: [f32; 8],
}

pub struct Projectiles {
    pub cap: u32,
    pub x: Vec<f32>, pub y: Vec<f32>, pub vx: Vec<f32>, pub vy: Vec<f32>,
    pub life: Vec<u32>,                 // 0 = free slot
    pub owner: Vec<u8>,
    pub generation: Vec<u16>,
    pub teleport: Vec<u8>,              // 1 on the spawn tick
    pub free: Vec<u32>,                 // LIFO free stack, capacity = cap, filled cap-1..=0 so slot 0 is used first
    pub live: u32,
}

pub struct Decos {
    pub count: u32,
    pub x: Vec<f32>, pub y: Vec<f32>, pub vx: Vec<f32>, pub vy: Vec<f32>,
    pub rot: Vec<f32>, pub spin: Vec<f32>,      // rad/s
    pub phase: Vec<f32>, pub bob_w: Vec<f32>,   // crystal bob
    pub z: Vec<f32>,
    pub kind: Vec<u8>,                          // Kind as u8, sorted: all rocks, then trees, crates, crystals
    pub tint: Vec<u32>,
    pub ranges: [(u32 /*kind*/, u32 /*start*/, u32 /*count*/); 4],
}

pub struct EventBuf { pub items: Vec<Event>, pub cap: u32, pub dropped: u32 } // cap 256, clear() each tick

pub struct World {
    cfg: WorldConfig, dt: f32, tick: u32,
    ticks: TickTuning,                  // Tuning converted to ticks
    arena: ArenaMap,
    players: Players, projectiles: Projectiles, decos: Decos, events: EventBuf,
    rng_respawn: Pcg32, rng_bots: Pcg32,
    cmds_rejected: u32, shots_dropped: u32,
}
```

Deco init (`World::new`, uses `Pcg32::new(seed, stream::WORLD_INIT)`): kind mix 40 % rock, 30 % tree, 20 % crate,
10 % crystal (counts by integer division, remainder to rocks); position uniform in the arena minus a 1 u border
and outside pillars (re-draw at most 8 times, then accept); rocks/trees `v = 0`, `spin = 0`; crates
`|v| ∈ [0.2, 1.0]` random direction, spin ±0.5; crystals same drift plus `bob_w ∈ [1, 3]` rad/s,
spin ±2. Tint from a 4-entry palette per kind, picked by rng.

Arena (`ArenaMap::new(half = 50.0)`): 4 outer walls 1 u thick just outside `±half`, 4 pillars 4×4 u centered at
`(±20, ±20)`, 8 spawn points on a circle of radius 35 facing the center.

### 6.4 Public API

```rust
impl World {
    pub fn new(cfg: WorldConfig) -> Result<World, WorldError>;    // the only allocating call
    /// Validates and latches commands for the next tick. Unknown kind, player >= 8, or a command for a
    /// player that is not connected (Input, Leave), or Join for one that is -> cmds_rejected += 1, skipped.
    /// Last Input per player wins.
    pub fn apply(&mut self, cmds: &[Command]);
    /// One fixed step. No allocation (EventBuf and every Vec are pre-sized).
    pub fn tick(&mut self);
    pub fn tick_count(&self) -> u32;
    pub fn dt(&self) -> f32;
    pub fn tick_hz(&self) -> u32;
    pub fn state_hash(&self) -> u64;

    // Read side for the snapshot writer (bins/wasm) and later rb_game_room. Borrowed slices, no copies.
    pub fn players(&self) -> &Players;
    pub fn projectiles(&self) -> &Projectiles;
    pub fn decos(&self) -> &Decos;
    pub fn events(&self) -> &[Event];          // this tick's events
    pub fn events_dropped(&self) -> u32;
    pub fn cmds_rejected(&self) -> u32;
    pub fn arena(&self) -> &ArenaMap;          // walls, spawns, half; for the static channel
}
```

`Join`: sets CONNECTED, BOT from `buttons & 1`, spawns at a free spawn point via `rng_respawn` (hp max,
invuln, generation++, TELEPORT). `Leave`: clears CONNECTED and ALIVE, keeps kills/deaths. Neither allocates or
emits events. `apply` runs before `tick`, whose prologue clears `teleport`, so `Join` marks the pending `joined`
mask and the prologue does `teleport = take(joined)`. The players of `connected_mask` start at spawn point `i`,
with the TELEPORT bit already visible at tick 0.

### 6.5 Tick pipeline (`World::tick`, fixed order)

| # | System | Work | Notes |
|---|---|---|---|
| 0 | prologue | `events.clear()`, `players.teleport = take(joined)`, `projectiles.teleport[..]` for slots set last tick (track a small list of ≤ 64 indices, else full clear) | |
| 1 | `bots::run` | for each connected bot: every `bot_retarget` ticks pick the nearest alive other player (ties → lower index); every wander interval pick a wander point (`rng_bots`); write a `Command::input` into `input[p]`: move toward wander point, aim = `atan2(target - pos) + range_f32(-err, err)`, FIRE if alive target within `bot_fire_range` | same command path as humans |
| 2 | `movement::run` | alive players: `(mx,my) = move_q / 32767`, if `len2 > 1` normalize; `v = m * speed`; `pos += v * dt`; resolve circle vs every wall AABB (closest point, push out along the normal; if center is inside, push out on the min-penetration axis); clamp to `±(half - r)`; `aim = angle_from_u16(aim_q)` | walls ≤ 16, 8 players |
| 3 | `fire::run` | `cooldown = cooldown.saturating_sub(1)`; alive + FIRE + cooldown 0 + free slot: pop `free`, `pos = player + dir * (r + 0.2)`, `v = dir * proj_speed`, `life = life_ticks`, `owner`, `generation = generation.wrapping_add(1)`, `teleport = 1`, `live += 1`, cooldown = fire ticks, event `Fire{a: p}` | no free slot → no shot, `shots_dropped += 1` (world counter, hashed, not in the M1–M3 stats block) |
| 4 | `projectiles::run` | for slot in `0..cap` with `life > 0`: `pos += v*dt`, `life -= 1`; outside arena or inside a pillar or `life == 0` → free (push slot on `free`, `life = 0`, `live -= 1`) | index order |
| 5 | `hits::run` | for each live projectile (ascending), for each player (ascending) that is alive, `!= owner`, `invuln == 0`: if `dist2 < (pr + rr)²`: `hp = hp.saturating_sub(damage)`, event `Hit{a: owner, b: victim}`, free the projectile, break; if `hp == 0`: clear ALIVE, `deaths += 1`, `kills[owner] += 1`, `respawn = respawn_ticks`, event `Kill{a: owner, b: victim}` | 256 × 8 tests max |
| 6 | `respawn::run` | dead + connected: `respawn -= 1`; at 0: spawn index `rng_respawn.below(spawn_count)`, set pos, `hp = max`, ALIVE, `invuln = invuln_ticks`, `generation += 1`, teleport bit, event `Respawn{a: p}`; alive: `invuln.saturating_sub(1)` | |
| 7 | `decos::run` | for i in 0..count (slices zipped): `x += vx*dt; y += vy*dt`; bounce: if `|x| > half - 0.5` → `vx = -vx`, `x = clampf(x, …)` (same for y); `rot = wrap_angle(rot + spin*dt)`; crystals only (contiguous range): `phase = wrap_angle(phase + bob_w*dt)`, `z = 0.5 + 0.25 * sin(phase)` | rocks/trees range skipped entirely (v = 0); ≈ 15k sin calls/tick |
| 8 | epilogue | `tick = tick.wrapping_add(1)` | |

Event capacity overflow: `events.dropped += 1`, event not stored.

### 6.6 `state_hash`

```rust
pub struct StateHasher(u64);   // word-wise FNV-1a 64: h = (h ^ word) * prime, one step per u32 word; fixed forever
impl StateHasher { pub fn u32(&mut self, v: u32); pub fn f32(&mut self, v: f32 /* canonical_bits */); pub fn u64(&mut self, v: u64); pub fn finish(&self) -> u64; }
```

Order: tick, cfg (seed lo/hi, tick_hz, deco_count, projectile_cap; the masks only matter in `new`), rng states, players (each array in field order, `joined` after `teleport`, a command as its 4 words), projectiles (every
slot, free or not, plus `free` stack contents up to its len and `live`), decos (each array), `cmds_rejected`, `shots_dropped`.
There is no `usize` method; lengths are hashed as `u32`. Cost ≈ 50k × 10 words → ≤ 1 ms native; call it every K
ticks (K chosen by the caller: tests every tick, worker debug every 60).

### 6.7 Perf and allocation

- `World::tick` 8 + 256 + 50k: ≤ 1.5 ms native release, ≤ 3 ms wasm. The deco loop dominates; write it as
  separate passes over contiguous ranges so LLVM autovectorizes the integrate/bounce pass.
- Zero allocation after `new` (test ticket T4 asserts with a counting allocator).
- Memory: decos ≈ 50k × 41 B ≈ 2 MB; projectiles ≈ 256 × 28 B.

---

## 7. `bins/wasm` (`rb_bin_wasm`) and `@repo/sim-wasm`

### 7.1 Files

```
crates/bins/wasm/Cargo.toml        crate-type = ["cdylib", "rlib"]; deps: rb_sim_world, rb_sim_contract,
                                   wasm-bindgen (exact pin), console_error_panic_hook (exact pin)
crates/bins/wasm/src/lib.rs        #[wasm_bindgen] Sim + free fns
crates/bins/wasm/src/merge.rs      InputMerger
crates/bins/wasm/src/snapshot.rs   SnapshotWriter (cull + pack into the slot image)
crates/bins/wasm/src/statics.rs    write_static(&World, &mut [u32])
apps/rust-api/.cargo/config.toml   [target.wasm32-unknown-unknown] rustflags = ["-C","target-feature=+simd128",
                                   "-C","link-arg=--max-memory=67108864"]
apps/rust-api/package.json         "build:wasm": "node ../../scripts/build-wasm.mjs", "build:wasm:dev": "… --dev"
scripts/build-wasm.mjs             cargo build → wasm-bindgen → wasm-opt
packages/sim-wasm/package.json     @repo/sim-wasm; exports { ".": "./src/index.ts" }; COMMITTED
packages/sim-wasm/src/index.ts     loadSimWasm(): typed wrapper, COMMITTED
packages/sim-wasm/src/api.ts       SimWasmModule / SimHandle interfaces, COMMITTED
packages/sim-wasm/src/parity.ts    compile-time check raw pkg ⊇ api (only in tsconfig.parity.json)
packages/sim-wasm/pkg/             wasm-bindgen output, GITIGNORED
turbo.json                         task "build:wasm" (inputs/outputs as v4 §3.4)
```

`scripts/build-wasm.mjs`: `cargo build -p rb_bin_wasm --target wasm32-unknown-unknown --profile wasm-release`
(`--dev`: profile `dev`), then `wasm-bindgen --target web --out-dir packages/sim-wasm/pkg --out-name sim
target/wasm32-unknown-unknown/<profile>/rb_bin_wasm.wasm`, then `wasm-opt -O3 --enable-simd` (from the pinned
`binaryen` npm devDependency; skipped with `--dev`). It checks `wasm-bindgen --version` equals the crate pin and
prints the exact `cargo install wasm-bindgen-cli --version =X --locked` line otherwise. It prints the raw and
brotli size.

### 7.2 Rust API

```rust
#[wasm_bindgen]
pub struct Sim {
    world: World,
    merger: InputMerger,
    cmds: Vec<Command>,          // cap MAX_PLAYERS + 64: merged commands for this tick
    input_words: Vec<u32>,       // JS writes raw Command words here; cap INPUT_STAGE = 256 * 4
    snap: Vec<u32>,              // the whole slot image (slot_bytes / 4), pointer never changes
    layout: SlotLayout,
    statics: Vec<u32>,           // static region image
    static_version: u32,
    events: Vec<u32>,            // this tick's events as words, cap 256 * Event::WORDS
    event_count: u32,
    writer: SnapshotWriter,
}

#[wasm_bindgen]
impl Sim {
    #[wasm_bindgen(constructor)]
    pub fn new(seed_lo: u32, seed_hi: u32, tick_hz: u32, deco_count: u32, bot_mask: u32) -> Result<Sim, JsError>;
    pub fn input_ptr(&self) -> u32;          // byte address of input_words in wasm memory
    pub fn input_cap(&self) -> u32;          // commands
    /// Reads `n` commands JS wrote at input_ptr into the merger. n > cap is clamped.
    pub fn push_inputs(&mut self, n: u32);
    /// merger.drain(&mut cmds) → world.apply(&cmds) → world.tick() → copy events to `events`.
    pub fn step(&mut self);
    /// Cull with the camera rect (world units, margin added by caller), pack header/pose/meta/stats.
    pub fn write_snapshot(&mut self, cam_x: f32, cam_y: f32, half_w: f32, half_h: f32, flags: u32);
    pub fn snapshot_ptr(&self) -> u32;  pub fn snapshot_len(&self) -> u32;   // bytes = slot_bytes
    pub fn static_ptr(&self) -> u32;    pub fn static_len(&self) -> u32;
    pub fn static_version(&self) -> u32;
    pub fn events_ptr(&self) -> u32;    pub fn event_count(&self) -> u32;
    pub fn tick(&self) -> u32;
    pub fn state_hash_lo(&self) -> u32; pub fn state_hash_hi(&self) -> u32;   // no BigInt
}
#[wasm_bindgen] pub fn contract_version() -> u32;
#[wasm_bindgen] pub fn contract_fingerprint_lo() -> u32;
#[wasm_bindgen] pub fn contract_fingerprint_hi() -> u32;
#[wasm_bindgen] pub fn wasm_memory() -> JsValue;          // wasm_bindgen::memory()
#[wasm_bindgen(start)] pub fn start() { console_error_panic_hook::set_once(); }
```

Pointers: `self.snap.as_ptr() as usize as u32` is safe code (pointer-to-int cast). No `unsafe` anywhere.
JS writes only into `input_words` and only between calls; Rust reads it as a fresh slice at the start of
`push_inputs` and never keeps a reference across calls.

### 7.3 `InputMerger`

```rust
pub struct InputMerger { latest: [Option<Command>; 8], buttons_or: [u32; 8], system: [Command; 64], system_len: u32 }
impl InputMerger {
    pub fn push(&mut self, c: Command);   // Input: latest[p] = c, buttons_or[p] |= c.buttons. Join/Leave: system queue (drop if full)
    pub fn drain(&mut self, out: &mut Vec<Command>); // system commands first (in arrival order), then one Input per
                                                     // player with buttons = buttons_or[p]; clears state. out cap pre-sized
}
```

Buttons are OR-ed across all inputs that arrived since the last tick, so a click shorter than one tick is
not lost. The world latches the last Input per player, so main sends Input only when it changes (§9.4).

### 7.4 `SnapshotWriter` (culling + pack)

Data flow per tick: `World` SoA → `snap: Vec<u32>` slot image (header, pose block, meta block, stats, trailer).

- Header: `contract_version`, fingerprint halves, `tick`, `sim_time = tick as f32 * dt`, `tick_hz`, caps,
  offsets from `SlotLayout`, `static_version`, `flags` (passed in: RESYNC/PAUSED from the worker),
  `slot_bytes`. `seq_begin` and the trailer stay 0 (JS owns them).
- Players `[0, 8)`: pose `(x, y, z = 0, aim)`; meta `(Kind::Player, anim = 0, tint = player palette[p],
  flags = VISIBLE if connected && alive && in view | TELEPORT if teleport bit | generation << 16)`.
- Projectiles `[8, 8 + cap)`: pose `(x, y, 0.5, rot)`, where `rot = atan2(vy, vx)` is computed only on the spawn
  tick (`teleport == 1`) and kept in a writer-side array `proj_rot: Vec<f32>` (velocity never changes in
  flight); meta `VISIBLE` only when `life > 0` and in view, `TELEPORT` on the spawn tick, `generation << 16`.
- Decos: rocks/trees are static: their pose words are written **once** at construction (and after a world
  reset); per tick only `meta.flags` (visibility) is rewritten. Crates/crystals: full pose + flags each tick.
- Culling: `in view = |x - cam_x| <= half_w && |y - cam_y| <= half_h` (rect already includes margin and the
  entity radius slack of 2 u). Invisible slots keep their last pose (no compaction; v4 §5.2).
  `visible_count` counts VISIBLE bits.
- Stats: `StatsHead { entity_total = 8 + live + count, projectile_count = live, cmds_rejected, events_dropped }`,
  then `PlayerStats` × 8 from `Players`.

Culling never touches `World`, so it cannot change `state_hash` (v4 §5.5).

Perf: ≤ 1 ms wasm for 50k (crates+crystals ≈ 15k full writes, 35k flag-only writes). Allocation: none.

### 7.5 Static image

`write_static` fills `statics` once in `Sim::new` (StaticHeader + walls + spawns + ranges: players,
projectiles, one per deco kind with `count > 0`). `static_version = 1`; it only changes if a future
`reset`/map change rewrites it.

### 7.6 `@repo/sim-wasm` (TS)

```ts
// api.ts: the subset of wasm-bindgen's output the engine uses (hand-written, checked by parity.ts in gates:web)
export interface SimHandle {
  input_ptr(): number; input_cap(): number; push_inputs(n: number): void; step(): void;
  write_snapshot(camX: number, camY: number, halfW: number, halfH: number, flags: number): void;
  snapshot_ptr(): number; snapshot_len(): number; static_ptr(): number; static_len(): number;
  static_version(): number; events_ptr(): number; event_count(): number; tick(): number;
  state_hash_lo(): number; state_hash_hi(): number; free(): void;
}
export interface SimWasmModule {
  createSim(seed: number, tickHz: number, decoCount: number, botMask: number): SimHandle;
  memory(): WebAssembly.Memory;
  contractVersion(): number; fingerprintLo(): number; fingerprintHi(): number;
}
// index.ts
export async function loadSimWasm(): Promise<SimWasmModule>;   // dynamic import of ../pkg/sim.js, await init()
```

`index.ts` imports `../pkg/sim.js` through one `// @ts-ignore -- generated by pnpm generate (pkg/ is gitignored)`
line with a file-scoped ESLint override for `@typescript-eslint/ban-ts-comment`, so `pnpm check` passes on a
fresh clone without a wasm build. `tsconfig.parity.json` includes `parity.ts`
(`const _: SimWasmRaw = raw satisfies …`) and runs in `gates:web` after `build:wasm`, so a drift between the
Rust exports and `api.ts` fails a gate.

---

## 8. `@repo/engine`

### 8.1 Files

```
packages/engine/package.json        @repo/engine; deps @repo/contract, @repo/sim-wasm; exports "./src/index.ts"
packages/engine/tsconfig.json       + "lib": ["es2022","dom","webworker"] where needed (worker file uses /// <reference lib="webworker" />)
packages/engine/src/index.ts        createEngine, types
packages/engine/src/engine.ts       Engine: rAF loop, frame pipeline
packages/engine/src/tier/detect.ts  detectTier()
packages/engine/src/shared/sab-layout.ts   computeSabLayout(), control word indices
packages/engine/src/shared/slot-ring.ts    SlotRingWriter, SlotRingReader (any ArrayBufferLike)
packages/engine/src/shared/input-ring.ts   InputRingWriter (main), InputRingReader (worker)
packages/engine/src/shared/event-ring.ts   EventRingWriter (worker), EventRingReader (main) implements EventCursor
packages/engine/src/shared/protocol.ts     worker messages (discriminated union on `t`)
packages/engine/src/shared/sim-runner.ts   SimRunner: one tick of the worker pipeline, used by worker (A/B) and inline host (D)
packages/engine/src/shared/fixed-step.ts   FixedStep scheduler math (epoch, due ticks, catch-up cap)
packages/engine/src/worker/sim-worker.ts   worker entry
packages/engine/src/host/worker-host.ts    main side of tier A and B
packages/engine/src/host/inline-host.ts    tier D
packages/engine/src/frame/frame-source.ts  FrameSource interface + FramePair
packages/engine/src/frame/ring-source.ts   SAB ring reader source (A, D)
packages/engine/src/frame/pool-source.ts   tier B source
packages/engine/src/clock/sim-clock.ts     SimClock (M3)
packages/engine/src/input/actions.ts       Action enum, ActionState
packages/engine/src/input/bindings.ts      Bindings type + DEFAULT_BINDINGS
packages/engine/src/input/keyboard-mouse.ts KeyboardMouseDevice
packages/engine/src/input/input-sampler.ts InputSampler → Command
packages/engine/src/render/adapter.ts      RendererAdapter and friends
packages/engine/src/perf/frame-stats.ts    FrameStats ring (p50/p95)
```

### 8.2 SAB layout and the slot ring

`computeSabLayout(slotBytes: number, staticBytes: number): SabLayout` (pure, used by worker to allocate and by
main to read; the worker sends the numbers in `ready`):

| Region | Offset | Size |
|---|---|---|
| control (Int32 words) | 0 | 256 B |
| static | 256 | `staticBytes` rounded to 64 |
| input ring | next | 256 × 16 B |
| event ring | next | 1024 × 24 B |
| slot 0..3 | next, each 64-aligned | `slotBytes` each |

Control words (`CTRL.*` in `sab-layout.ts`):

| Word | Name | Writer | Meaning |
|---|---|---|---|
| 0 | `LATEST` | worker | `slot | (seq << 2)`; seq is 30-bit wrapping, -1 = none yet |
| 1 | `HELD` | main | bitmask of slots main is reading |
| 2 | `WRITING` | worker | slot being written, -1 = none |
| 3 | `STATIC_VERSION` | worker | |
| 4 | `WORKER_FLAGS` | worker | 1 running, 2 paused, 4 fatal |
| 5 | `EPOCH_SEQ` | worker | seqlock for words 8–10 (odd = writing) |
| 8–9 | `EPOCH_MS` (Float64 at byte 32) | worker | worker-clock ms of `EPOCH_TICK` |
| 10 | `EPOCH_TICK` | worker | |
| 11 | `TICK_HZ` | worker | |
| 12–15 | `TICK_US_AVG`, `TICK_US_MAX`, `TICKS_DROPPED`, `SNAPS_SKIPPED` | worker | telemetry |
| 16–20 | `CAM_X`, `CAM_Y`, `HALF_W`, `HALF_H` (Float32), `CAM_SEQ` | main | cull rect; a torn read only mis-culls one tick (the margin covers it), so no atomics on the floats |
| 24–26 | `IN_HEAD` (main), `IN_TAIL` (worker), `IN_CAP` | | input ring |
| 28–29 | `EV_WRITE` (worker), `EV_CAP` | | event ring, `EV_WRITE` = total events ever written (wrapping u32) |

```ts
export class SlotRingWriter {          // worker (tier A) or inline host (tier D)
  constructor(sab: ArrayBufferLike, layout: SabLayout);
  /** Picks slot ∉ {latest, held}, claims it in WRITING, re-checks HELD; returns the slot. Never fails with 4 slots. */
  begin(): number;
  /** Atomics.store seq_begin, U8 set of body (bytes 4 .. slotBytes-4) from `src`, Atomics.store seq_end,
   *  Atomics.store LATEST, WRITING = -1. `src` is the precomputed Uint8Array over the wasm slot image. */
  commit(slot: number, src: Uint8Array): void;
}
export class SlotRingReader {          // main
  constructor(sab: ArrayBufferLike, layout: SabLayout);
  readonly views: readonly FrameView[];            // 4, made once
  latest(): number;                                // slot or -1
  tickOf(slot: number): number;                    // header TICK via Atomics.load
  /** Atomics.store HELD = mask; then Atomics.load WRITING; returns mask minus a slot being written. */
  hold(mask: number): number;
  /** seq_begin == seq_end == expected seq (Atomics.load). */
  intact(slot: number): boolean;
  seqOf(slot: number): number;                     // seq_begin
}
```

**Writer protocol (`begin` + `commit`)**

```
cand = first s in 0..3 with s != latestSlot && !(HELD & 1<<s)   // HELD read with Atomics.load
loop (max 4):
  Atomics.store(WRITING, cand)
  h = Atomics.load(HELD)
  if !(h & 1<<cand): break                    // reader will see WRITING before using cand
  cand = next s != latestSlot && !(h & 1<<s)
seq = (seq + 1) & 0x3FFFFFFF
Atomics.store(u32[slot.SEQ_BEGIN], seq)
u8.set(src_body, slot+4)                        // memcpy, precomputed views only
Atomics.store(u32[slot.TRAILER], seq)
Atomics.store(LATEST, slot | seq << 2)
Atomics.store(WRITING, -1)
```

**Reader protocol (per frame, `RingSource.acquire`)**

```
L = latest(); if L < 0 → no frame
pick curr/prev by tick (8.5) from the 4 headers (Atomics.load of TICK; only slots with intact() true)
got = hold(mask(prev)|mask(curr))   // store HELD, then load WRITING; a slot in WRITING is dropped from use
re-check intact(prev), intact(curr) and their ticks; if curr dropped → keep last frame's pair (count `stale`)
```

Why it is safe: `HELD` store → `WRITING` load (reader) and `WRITING` store → `HELD` load (writer) are
seq-cst Atomics, so at least one side sees the other (Dekker). Either the writer avoids the slot, or the
reader sees the claim and does not use it. `seq_begin/seq_end` stays as a second check (counter `torn`,
expected 0). The held mask is kept until the next frame's `hold`, so the renderer may read the views
during `draw`.

### 8.3 Input ring and event ring

```ts
export class InputRingWriter {   // main
  constructor(sab: ArrayBufferLike, layout: SabLayout);
  /** Copies Command.WORDS words from `src[at..]`. false (and dropped++) when full. */
  push(src: Uint32Array, at: number): boolean;
  readonly dropped: number;
}
export class InputRingReader {   // worker
  /** Copies up to `max` commands into `dst` (the wasm input view), word loop, then Atomics.store(IN_TAIL). Returns n. */
  drainInto(dst: Uint32Array, max: number): number;
}
export class EventRingWriter {   // worker: copies sim events (wasm view) into the ring, then Atomics.store(EV_WRITE)
  write(src: Uint32Array, count: number): void;
}
export class EventRingReader implements EventCursor {   // main
  /** Starts at the current EV_WRITE at construction. If write - read > cap: read = write - cap, lost += gap. */
  next(out: Uint32Array, outF32: Float32Array): boolean;
  readonly lost: number;
}
```

Index math is `u32` wrapping: `(head - tail) >>> 0`. Element index = `index & (cap - 1)` (caps are powers of 2).

### 8.4 Worker (`sim-worker.ts`) and `SimRunner`

Messages (`protocol.ts`, discriminated on `t`):

```ts
type ToWorker =
  | { t: 'init'; tier: 'A' | 'B'; seed: number; tickHz: 30 | 60; decoCount: number; botMask: number }
  | { t: 'visibility'; hidden: boolean }
  | { t: 'input'; words: Uint32Array; count: number; cam: Float32Array }     // tier B only, transfer `words.buffer`
  | { t: 'return'; buf: ArrayBuffer }                                        // tier B only, transfer
  | { t: 'stop' };
type FromWorker =
  | { t: 'ready'; timeOrigin: number; sab: SharedArrayBuffer | null; layout: SabLayout; staticBuf: ArrayBuffer | null;
      contract: { version: number; lo: number; hi: number }; slotBytes: number }
  | { t: 'frame'; buf: ArrayBuffer; tick: number; eventCount: number }      // tier B, transfer
  | { t: 'epoch'; epochMs: number; epochTick: number }                      // tier B only (A uses the seqlock)
  | { t: 'fatal'; message: string; stack: string };
```

`SimRunner` (shared by worker and inline host):

```ts
export class SimRunner {
  static async create(cfg: SimConfig): Promise<SimRunner>;     // loadSimWasm, createSim, build wasm views
  readonly slotBytes: number; readonly staticBytes: number;
  /** Rebuilds the 4 wasm views if memory.buffer changed identity (cheap identity compare per call). */
  private refreshViews(): void;
  inputView(): Uint32Array;           // over input_words
  snapshotBytes(): Uint8Array;        // over snap
  eventsView(): Uint32Array;
  staticBytesView(): Uint8Array;
  /** push_inputs(n); step(); write_snapshot(cam, flags). Returns tick. */
  tick(nInputs: number, cam: Float32Array, flags: number): number;
}
```

Tick loop (`FixedStep`), worker side:

- `epochMs = performance.now()`, `epochTick = 0` at start; tick `n` is due at `epochMs + (n - epochTick) * 1000 / hz`.
- `schedule()`: `setTimeout(step, max(0, due - now - 1))`. Browsers clamp nested timeouts to ≥ 4 ms; at 60 Hz
  (16.7 ms) that is fine, the interpolation absorbs ±4 ms jitter.
- `step()`: run all due ticks, **max 3 per wakeup**; beyond that drop the backlog: `TICKS_DROPPED += k`, reset
  epoch to now with `epochTick = current tick`, set RESYNC on the next snapshot, publish the epoch (seqlock in
  A, `epoch` message in B).
- Per tick, tier A: `n = inputReader.drainInto(runner.inputView(), cap)`; read cam floats from control;
  `runner.tick(n, cam, flags)`; `writer.commit(writer.begin(), runner.snapshotBytes())`; events →
  `EventRingWriter.write`; telemetry (EMA of `performance.now()` deltas, µs, `Atomics.store`).
  Only the **last** due tick of a wakeup writes a snapshot (earlier ones skip `write_snapshot` and the copy);
  events are copied for every tick.
- Tier B: inputs come from the `input` messages received since the last tick, copied into the wasm input view
  (the message arrays are small copies, not transferred, and are dropped after the copy). Snapshot: take a buffer
  from the pool (6 × `slotBytes + eventsBytes`, allocated once); if empty → `SNAPS_SKIPPED++` (sim still
  ticks); copy the slot image + this tick's events (all ticks since the last frame, appended, cap 1024) into
  it; `postMessage({t:'frame', …}, [buf])`.
- `visibility hidden` → stop scheduling, set PAUSED. `visible` → reset epoch to now (no catch-up), set RESYNC on
  the next snapshot.
- Any exception (including a wasm trap from a Rust panic with `panic = "abort"`) → `fatal` message, stop.
  The panic hook already printed the Rust message to the console.

Perf: worker JS overhead per tick ≤ 0.6 ms (one 1.6 MB `Uint8Array.set` ≈ 0.2–0.4 ms; ring/event loops are a
few hundred words). Allocation: none in tier A after `ready`; tier B allocates only `postMessage` wrappers.

### 8.5 Frame sources, pair selection and the clock

```ts
export interface FramePair { prev: FrameView; curr: FrameView; alpha: number; resync: boolean }
export interface FrameSource {
  /** Fills `out` for this frame. false = nothing to draw yet. Never allocates (tier B: see pool-source). */
  acquire(nowMs: number, out: FramePair): boolean;
  readonly events: EventCursor;
  readonly counters: SourceCounters;   // { torn, stale, lost, dropped } plain numbers
  dispose(): void;
}
```

Pair selection (same rule in all tiers, implemented once in `frame-source.ts` as
`selectPair(ticks: ArrayLike<number>, valid: number /*mask*/, renderTick: number, out: {prev, curr}): void`):

- `renderTick` = `clock.renderTick(nowMs)` (M3) or, in M2, `+Infinity` (always newest, `alpha = 1`).
- `curr` = slot with the smallest tick `> renderTick`; `prev` = slot with the largest tick `≤ renderTick`.
- No `curr` (sim behind the clock) → `prev = curr = newest`, `alpha = 1`.
- No `prev` (just resynced or first frame) → `prev = curr`, `alpha = 1`.
- `alpha = (renderTick - prev.tick) / (curr.tick - prev.tick)` clamped to [0, 1].
- A frame with RESYNC in `curr.flags` → snap: `prev = curr`, `alpha = 1`, `resync = true`, and the clock
  re-reads the epoch.

`SimClock` (M3):

```ts
export class SimClock {
  /** offsetMs = mainTimeOrigin - workerTimeOrigin (0 in tier D): now_main + offset = worker time. */
  constructor(offsetMs: number, tickHz: number);
  setEpoch(epochMs: number, epochTick: number): void;   // tier B message / tier A seqlock read
  readEpochFrom(ctrl: Int32Array, ctrlF64: Float64Array): void; // seqlock: retry while EPOCH_SEQ odd or changed (max 4)
  /** Fractional sim tick to render: (now + offset - epochMs) * hz / 1000 + epochTick - 1  (render one tick late). */
  renderTick(nowMs: number): number;
}
```

`performance.timeOrigin` differs between worker and main (v4 §4.2), hence the offset. The worker's
`timeOrigin` arrives in `ready`. All math in f64 (deviation 13).

Tier B pool source (`pool-source.ts`): keeps up to 6 received frames in a fixed array sorted by tick; each
arrival makes one `FrameView` over the new `ArrayBuffer` (transfer gives a new object, so a view per frame is
unavoidable in tier B) and drains that frame's events into a fixed main-side event queue (cap 1024) that
backs `events`. After selection, every buffer older than `prev` is posted back with `{t:'return'}`. Never
holds more than 4 (2 in use + newest + 1 spare); extras are returned at once.

Tier D (`inline-host.ts`): `SimRunner` on main, a `SlotRingWriter`/`Reader` over a plain `ArrayBuffer`
(Atomics work on non-shared Int32Array), `FixedStep` driven from the rAF callback before `acquire`
(max 3 ticks per frame). Debug hook `stepTicks(n)` for tests (runs `n` ticks synchronously, writes a snapshot).

### 8.6 Engine and the frame pipeline

```ts
export type Tier = 'A' | 'B' | 'D';
export interface SimConfig { seed: number; tickHz: 30 | 60; decoCount: number; botMask: number }
export interface EngineOptions {
  canvas: HTMLCanvasElement;
  renderer: RendererAdapter | Promise<RendererAdapter>; // a promise: the host starts while its chunk loads
  rendererOptions: RendererOptions;
  sim: SimConfig;
  tier?: Tier;                                // default detectTier(); `?tier=A|B|D` overrides (debug/tests)
  onFrame(ctx: FrameContext): void;           // app: camera, input, HUD. Called after acquire, before draw
  onFatal(err: EngineFatal): void;
}
export interface FrameContext {
  readonly pair: FramePair; readonly nowMs: number; readonly frameMs: number;
  readonly events: EventCursor; readonly static: StaticView | null;
  readonly perf: EnginePerf; readonly tier: Tier;
}
export interface EnginePerf {           // one object, mutated in place
  fps: number; frameP50: number; frameP95: number; acquireMs: number; drawMs: number;
  tickUsAvg: number; tickUsMax: number; ticksDropped: number; snapsSkipped: number;
  torn: number; stale: number; eventsLost: number; inputDropped: number;
}
export interface Engine {
  readonly tier: Tier;
  readonly input: InputSampler;
  /** World-space cull rect including margin. Written to control words (A/D) or the next input message (B). */
  setCullRect(cx: number, cy: number, halfW: number, halfH: number): void;
  start(): void; stop(): void; dispose(): void;
  stepTicks?(n: number): void;            // tier D only
}
export async function createEngine(opts: EngineOptions): Promise<Engine>;
export function detectTier(): Tier;       // crossOriginIsolated && typeof SharedArrayBuffer === 'function' ? 'A' : 'B'
```

`createEngine`: detect tier → side by side, (start host (worker A/B or inline D) → wait `ready` → build views)
and (await the renderer → `renderer.init(canvas, opts)`) → assert contract (`FrameView.assertContract` +
`loadSimWasm` versions; mismatch → `onFatal({kind:'contract', …})`) → return. `start()` begins rAF; the first
frame calls `renderer.applyStatic(staticView)`. A failure on either side disposes the other.

Per rAF frame (`engine.ts`), in this order:

1. `now = performance.now()`; tier D: `inline.advance(now)`.
2. `source.acquire(now, pair)`; if false → `requestAnimationFrame` and return.
3. If `curr.staticVersion !== lastStatic` → `renderer.applyStatic(staticView)`.
4. `opts.onFrame(ctx)` (app: camera follow, `renderer.setCamera`, `engine.setCullRect`, `input.sample()`,
   HUD tick at 12 Hz).
5. `renderer.draw(pair.prev, pair.curr, pair.alpha)`.
6. perf counters (`performance.now()` deltas into `FrameStats`), `performance.mark` only when the debug flag
   is set.

`document.visibilitychange` → `{t:'visibility'}` (A/B) or pause FixedStep (D). rAF stops by itself.

Fatal (`worker.onerror`, `fatal` message, contract mismatch, renderer device lost without recovery) →
`stop()` and `onFatal`. The app shows an overlay with a reload button (minimal M3 recovery).

Budget: steps 1–3 ≤ 0.05 ms; the engine itself adds ≤ 0.1 ms per frame. Allocation: none in tier A/D.

### 8.7 Renderer adapter interface (`render/adapter.ts`)

v4 §6 interface plus the camera and picking methods the arena needs.

```ts
export interface RendererOptions {
  dpr: number;
  backend?: 'auto' | 'webgl2' | 'webgpu';   // three: auto picks WebGPU when available; pixi ignores webgpu (flag only)
  antialias: boolean;
  debug: boolean;
}
export interface CameraState {               // world units; renderers map sim (x, y, z) to their axes
  targetX: number; targetY: number;
  zoom: number;                              // world units visible vertically
  tilt: number;                              // radians from straight down (three only; pixi ignores)
}
export interface ViewRect { cx: number; cy: number; halfW: number; halfH: number }   // world AABB of the view
export interface RenderStats { drawCalls: number; triangles: number; uploadMs: number; backend: string }

export interface RendererAdapter {
  init(canvas: HTMLCanvasElement, opts: RendererOptions): Promise<void>;
  applyStatic(view: StaticView): void;                        // builds ground, walls, per-range meshes
  draw(prev: FrameView, curr: FrameView, alpha: number): void;
  resize(w: number, h: number, dpr: number): void;            // CSS px
  setCamera(cam: Readonly<CameraState>): void;
  /** World AABB visible on screen, written into `out` (no allocation). */
  viewRect(out: ViewRect): void;
  /** Screen CSS px -> world point on the ground plane, into `out` (length 2). false if it misses. */
  screenToWorld(sx: number, sy: number, out: Float32Array): boolean;
  stats(out: RenderStats): void;
  onDeviceLost?(cb: () => void): void;
  dispose(): void;
}
```

Renderer `draw` contract (both renderers):

- Upload policy per instance range (players, projectiles, each deco kind): keep `uploadedPrevSeq`,
  `uploadedCurrSeq`. Same pair as last frame → upload nothing, only set `alpha`. `prev.seq === uploadedCurrSeq`
  (the usual one-tick advance) → swap the prev/curr GPU buffers (ping-pong) and upload only `curr`. Otherwise
  upload both.
- Upload = one `set`/`bufferSubData` per block per range: pose range `pose.subarray(start*4, (start+count)*4)`
  and meta range, **subarrays made once in `applyStatic`** for each of the 4 slot views (and per tier-B frame
  view: a tiny per-view cache keyed by the view object, reset when the view changes).
- Shader per instance: `g = (metaPrev.flags >>> 16) == (metaCurr.flags >>> 16) && !(metaCurr.flags & TELEPORT)`;
  `a = g ? alpha : 1`; `pos = mix(prevPos, currPos, a)`; `rot = prevRot + angleDiff(prevRot, currRot) * a`
  (`angleDiff` = `mod(d + PI, TAU) - PI`); invisible (`!(metaCurr.flags & VISIBLE)`) → collapse the vertex
  (`gl_Position = vec4(2.0, 2.0, 2.0, 1.0)`, outside clip); tint unpacked from `0xRRGGBBAA`.
- If a browser rejects SAB-backed views in `bufferSubData`/`writeBuffer` (WebGL2 and WebGPU allow shared views
  per spec; verify per engine), copy into a per-range staging array made in `applyStatic` first. Detect once at
  init with a 16-byte probe upload.

---

## 9. Input → Command

### 9.1 Files

`packages/engine/src/input/{actions,bindings,keyboard-mouse,touch,input-sampler}.ts` and
`apps/web/src/features/controls/{bindings,controls,touch-mode,touch-overlay}.ts` + `touch.css` (app-owned bindings, v4 §13: input map is the app's).

### 9.2 Types

```ts
export const Action = { MoveUp: 0, MoveDown: 1, MoveLeft: 2, MoveRight: 3, Fire: 4, ToggleDebug: 5 } as const;
export type Action = (typeof Action)[keyof typeof Action];
export const ACTION_COUNT = 6;

export interface Bindings {                     // plain data; saved to localStorage by the app (rebind = later)
  keys: Readonly<Record<string, Action>>;       // KeyboardEvent.code -> action, e.g. KeyW -> MoveUp
  mouseButtons: Readonly<Record<number, Action>>; // 0 -> Fire
}
export const DEFAULT_BINDINGS: Bindings;        // WASD + arrows, Space and mouse 0 = Fire, F3 = ToggleDebug

export class ActionState {
  readonly down: Uint8Array;                    // ACTION_COUNT
  readonly pressed: Uint8Array;                 // edge since last sample, cleared by sampler
  pointerX: number; pointerY: number;           // CSS px relative to canvas
  moveX: number; moveY: number;                 // analog move, length <= 1, sim axes (y up)
  aimSource: AimSource;                         // Pointer (mouse) | Direction (touch stick)
  aimX: number; aimY: number;                   // Direction: unit vector, sim axes; (0, 0) = keep facing
}
export interface InputDevice { attach(target: HTMLElement, state: ActionState): void; detach(): void }
export class KeyboardMouseDevice implements InputDevice { constructor(bindings: Bindings) }
// listeners added once in attach; handlers write into ActionState only (lookups in a Map built at construction,
// event.code string comes from the browser, nothing allocated by us). Window blur → clear all `down`.
// contextmenu prevented on the canvas. Pointer events with pointerType 'touch' are ignored (TouchDevice's).
// Gamepad devices implement the same interface later (M9).
export class TouchDevice implements InputDevice   // twin virtual sticks, see 9.5

export class InputSampler {
  constructor(state: ActionState, sink: CommandSink, player: number);
  /** aimWorldX/Y: pointer projected to world; selfX/Y: own interpolated position. Packs a Command into a
   *  preallocated Uint32Array(4) and sends it only if any word differs from the last sent (or 500 ms passed). */
  sample(aimWorldX: number, aimWorldY: number, selfX: number, selfY: number): void;
  readonly state: ActionState;
}
export interface CommandSink { push(words: Uint32Array, at: number): boolean }   // InputRingWriter, or tier-B batcher
```

### 9.3 Mapping

- `moveX = right - left`, `moveY = up - down` (sim y up; renderers map it), normalized when both set
  (`* Math.SQRT1_2`), then `packInput` quantizes to i16. With no Move* action held, the analog
  `state.moveX/moveY` is used as is (the sim clamps the length, it does not normalise, so a half-pushed
  stick walks at half speed).
- With `AimSource.Direction` the app does not call `screenToWorld`: the aim point is own position +
  direction × 8 u, or the current facing while the direction is (0, 0). Same for 2D and 3D; under the 3D
  tilt a diagonal drag is read on the ground plane, not along its foreshortened screen angle.
- `aim = Math.atan2(aimWorldY - selfY, aimWorldX - selfX)` (TS math is fine: the value is quantized before it
  enters the sim, and the sim only sees the u16).
- `buttons = FIRE` while Fire is down **or** was pressed since the last sample.
- Tier B sink batches the commands of a frame into a preallocated `Uint32Array(64*4)`, posted with the camera in
  one `input` message per frame **only when non-empty or the camera moved** (copy, not transfer, of a small
  array: one allocation per message, accepted exception).

### 9.4 Perf and allocation

`sample` ≤ 0.02 ms, zero allocation (comparisons over 4 words). Inputs are sent on change, so the input ring
sees a few commands per second when idle and ≤ 1 per frame when active.

### 9.5 Touch (mobile web)

- **`TouchDevice`:** Pointer Events with `pointerType === 'touch'` on the canvas, one finger per half, tracked
  by `pointerId`. Both sticks float (centred where the finger lands), radius 60 CSS px. Left: move, dead
  zone 10 %, rescaled so speed starts at 0. Right: aim, dead zone 20 % (so a shaky tap stays a tap); Fire is
  held past it. A touch of at most 250 ms that never left it fires once toward the facing direction.
  `pointercancel`, window blur and a hidden page release the sticks. Preallocated state, no allocation in
  the handlers.
- **Mode** (`features/controls`): starts as touch when `(pointer: coarse)` matches
  (`device.isTouch` of `@repo/platform`); a touch `pointerdown`
  switches to touch, a mouse pointer event or a key outside a text field switches back. Both devices stay
  attached. The mode sets the `touch` class on `<html>` and the HUD help line. `?touch=1` forces touch mode;
  `?touch=0` forces keyboard/mouse and attaches no TouchDevice. No user-agent sniffing.
- **Overlay:** DOM only (outside the renderers): base + knob per stick, written with `transform` only on
  frames after a stick changed (the two strings are the allocation); resting rings inside the safe area; a
  rotate hint in portrait, with the HUD help line under it (at the top, it overlaps the scoreboard on a phone); a fullscreen button where `requestFullscreen` exists (not on iPhone).
- **Page:** viewport `viewport-fit=cover`, no user zoom; canvas `touch-action: none`, height `100dvh`; no
  selection or callout outside inputs; `#hud` is inset by the safe area; smaller HUD text under 600 px wide
  or 500 px high.
- **Defaults when the page starts in touch mode:** renderer 2D (the only one left after `--keep`),
  `deco_count` 8 000 (`?deco=` / `?decos=` override, `?renderer=` overrides). DPR is capped at 2 in both
  modes, and in touch mode the canvas is also capped at 1920 × 1080 pixels (DPR not below 1 for that);
  `?dpr=` (0.5..4) overrides both. A later mode switch does not change them.
- **Online:** `NetSim` keeps held buttons latched between ticks. A press shorter than a tick stays until a
  tick has run it. Without this a held Fire with an unchanged command only fired on the 500 ms resend.

---

## 10. Renderers

### 10.1 `@repo/renderer-three` (3D)

Files:

```
packages/renderer-three/package.json   deps: three (exact pin, import only from 'three/webgpu' and 'three/tsl'),
                                        @repo/contract; peer/type dep @repo/engine
packages/renderer-three/src/index.ts   export function createThreeRenderer(): RendererAdapter
packages/renderer-three/src/three-renderer.ts   ThreeRenderer implements RendererAdapter
packages/renderer-three/src/instanced-range.ts  InstancedRange: one InstancedMesh + 4 instanced attributes + upload policy
packages/renderer-three/src/instance-material.ts makeInstanceMaterial(): TSL node material (interp, visibility, tint)
packages/renderer-three/src/geometries.ts       low-poly geometry per Kind
packages/renderer-three/src/static-scene.ts     ground, walls, pillars from StaticView
packages/renderer-three/src/camera-rig.ts       PerspectiveCamera + setCamera/viewRect/screenToWorld (no allocation)
```

- `WebGPURenderer` from `three/webgpu`, `await renderer.init()`. The backend is chosen first
  (`backend-select.ts`): `webgl2`, or WebKit unless `webgpu` is asked for, → `forceWebGL: true`. Before WebGPU is
  used, a 32 × 32 test frame with the game's materials is drawn on a scratch canvas and read back; a GPU error, a
  blank frame or 4 s without an answer → WebGL2, with a console warning.
- three is patched (`patches/three@0.187.0.patch`) so that its per-frame path allocates nothing it can avoid
  (docs/performance.md lists what is left). The patch has to be redone when the pin moves.
  Both backends use the **instanced-attribute path** (TSL compiles to GLSL and WGSL); the storage-buffer path is
  M8. Axis map: sim `(x, y, z)` → three `(x, z_up, -y)`: three `x = x`, `y = z`, `z = -y`.
- `InstancedRange` per StaticView range (players, projectiles, 4 deco kinds = 6 meshes):
  - `InstancedMesh(geometry, material, count)`, `frustumCulled = false` (culling is done in Rust),
    `instanceMatrix` unused (the node material ignores it; set `count` only).
  - Attributes: `aPosePrev`, `aPoseCurr` (`InstancedBufferAttribute(Float32Array(count*4), 4)`, usage
    `StreamDrawUsage`; not `DynamicDrawUsage`, which three r187 re-uploads on every render, changed or not),
    `aMetaPrev`, `aMetaCurr` (`Uint32Array(count*4)`, 4, `gpuType = IntType` so WebGL uses
    `vertexAttribIPointer`). Upload: `attr.array.set(sub)` + `attr.needsUpdate = true` (or the staging-free
    direct path if three exposes it; `addUpdateRange` limits to the range).
  - Ping-pong: two attribute pairs; swapping = `geometry.setAttribute('aPosePrev', B)` etc. (attribute objects
    made at init; setAttribute with an existing object allocates nothing).
- Material (`makeInstanceMaterial(kindParams)`): `MeshBasicNodeMaterial` with Lambert lighting under one
  hemisphere and one directional light written in TSL (`shading.ts`; no shadows, no light objects).
  `renderer.lighting.enabled = false`, `outputColorSpace = LinearSRGBColorSpace` and the materials encode sRGB,
  so three renders straight to the canvas without its output pass; `sortObjects = false` and the static meshes
  are added last. `draw` is skipped while the GPU is more than two draws behind the last marked draw
  (`gpu-queue.ts`: a fence on WebGL2, `onSubmittedWorkDone` on WebGPU): without vsync the command queue otherwise
  grows until a call blocks for up to 0.8 s. `alpha` is a `renderGroup` uniform. Nodes: `instancedBufferAttribute` for the four attributes, `uniform(alpha)` shared by all
  ranges, `positionNode` = rotate local position around up by interpolated rot, scale by `visible ? 1 : 0`
  plus clip-collapse, add interpolated position; `colorNode` = tint unpack (`(t >> 24) & 255` …) / 255.
  If TSL rejects `uvec4` attributes on a backend, fall back to `Float32` attributes over the same bytes and
  `floatBitsToUint` via TSL `bitcast` (verify in the chunk; note the result in decisions).
- Geometries (triangles): player = cylinder 12 seg + cone nose (≈ 60), projectile = icosahedron detail 0 (20),
  rock = icosahedron (20), tree = cone 6 seg (12), crate = box (12), crystal = octahedron (8).
  50k deco ≈ 0.7 M triangles total.
- Static scene: ground plane (1 draw), walls + pillars as one `InstancedMesh` of boxes (1 draw).
- Camera rig: `PerspectiveCamera(fov 50)`, positioned above `(targetX, targetY)` at the distance that shows
  `zoom` units vertically, tilted by `tilt` (default 0.6 rad). `screenToWorld`: ray from NDC to the ground plane
  (reused `Vector3`/`Raycaster`). `viewRect`: intersect the 4 corner rays with ground, AABB, plus nothing (the
  engine caller adds the margin).
- `stats`: `renderer.info.render.drawCalls`/`triangles` (names per pinned version), `uploadMs` measured around
  uploads, `backend = renderer.backend.isWebGPUBackend ? 'webgpu' : 'webgl2'`.
- Device lost: `renderer.onDeviceLost` → call the registered callback; the engine treats it as fatal in M3
  (rebuild from `static` + caches is M9).

**Draw-call plan (three):** ground 1 + walls 1 + players 1 + projectiles 1 + deco 4 = **8** (≤ 12 budget with
debug helpers). Budget: upload ≤ 1 ms (≤ 2 × 0.8 MB per frame on a full re-upload, 0.8 MB on ping-pong),
submit ≤ 4 ms desktop iGPU at 50k. Zero allocation in our `draw` code; the allocations left are inside three
(`apps/web/e2e/heap.spec.ts` holds their ceiling, `docs/performance.md` lists them).

### 10.2 `@repo/renderer-pixi` (2D)

Files:

```
packages/renderer-pixi/package.json    deps: pixi.js (exact 8.x pin), @repo/contract; type dep @repo/engine
packages/renderer-pixi/src/index.ts    export function createPixiRenderer(): RendererAdapter
packages/renderer-pixi/src/pixi-renderer.ts   PixiRenderer implements RendererAdapter
packages/renderer-pixi/src/instanced-quads.ts  InstancedQuads: Mesh + Geometry(instance attributes) + Shader
packages/renderer-pixi/src/shaders.ts          GLSL ES 3.00 vertex/fragment (GlProgram); GpuProgram is M8
packages/renderer-pixi/src/atlas.ts            procedural atlas: draws one frame per Kind on a canvas at init
packages/renderer-pixi/src/static-layer.ts     ground grid + walls (Graphics, built once)
packages/renderer-pixi/src/camera-2d.ts        container transform, viewRect, screenToWorld (affine inverse)
```

- `new Application()`, `await app.init({ canvas, preference: 'webgl', antialias, resolution: dpr,
  autoDensity: false, autoStart: false })` (the page CSS sizes the canvas); the engine's rAF drives `app.renderer.render(app.stage)` inside
  `draw` (no Pixi ticker).
- Scene: `stage` → `world` container (camera transform) → [static layer, deco quads, projectile quads,
  player quads] in that order (= layer order, deviation 2).
- `InstancedQuads` per range group: a unit quad (4 vertices, 6 indices) + instance attributes `aPosePrev`,
  `aPoseCurr` (`float32x4`, `instance: true`), `aMetaPrev`, `aMetaCurr` (`uint32x4`, `instance: true`), each on
  its own `Buffer({ data, usage: VERTEX | COPY_DST })`; `geometry.instanceCount = count`. Upload:
  `gl.bufferSubData` with the frame view's subarray into the buffer Pixi created
  (`renderer.buffer.updateBuffer(buffer).buffer`), so `buffer.update()` is never called and nothing is copied on
  the CPU. A 16-byte probe at init falls back to a staging copy if the browser rejects `SharedArrayBuffer`
  views. `draw` is skipped while the GPU is more than two draws behind the last fenced upload (`gpu-queue.ts`):
  without vsync the command queue otherwise grows until `bufferSubData` blocks for up to 1 s. If Pixi's GL backend cannot bind integer attributes
  (check `getGlTypeFromFormat` / attribute setup in the pinned 8.x), fall back to `float32x4` over the same
  bytes + `floatBitsToUint` in GLSL (decision note).
- All deco kinds share one `InstancedQuads` (they are contiguous in slot order): kind → atlas frame from a
  `uniform vec4 uFrames[8]`, size per kind from `uniform vec2 uSize[8]`. So deco is **1 draw**.
- Shader: same interpolation/visibility/tint rules as §8.7; rotation via 2×2 matrix; `uWorld` = container
  world transform × projection (Pixi's global uniforms).
- Atlas: 256×256 canvas, circle (player), small circle (projectile), blob (rock), triangle (tree),
  square (crate), diamond (crystal), white with alpha so tint colors them. Built once into a `Texture`.
- pixi.js is patched (`patches/pixi.js@8.23.0.patch`) so that its per-frame path allocates nothing it can avoid
  (docs/performance.md lists what is left). The patch has to be redone when the pin moves.
- Camera: pixels per unit = `screenHeightPx / zoom`; `world.position` centers `target`; y flipped (sim y up).
  `screenToWorld`/`viewRect` from the affine inverse, no allocation.
- `stats`: count draws by wrapping the GL context `drawElementsInstanced`/`drawElements` once at init in debug
  mode only; otherwise report the planned count.

**Draw-call plan (pixi):** static layer ≤ 2 (ground grid + walls Graphics) + deco 1 + projectiles 1 +
players 1 = **≤ 5** (≤ 8 budget). Same upload policy and budgets as three; submit ≤ 3 ms desktop.

---

## 11. HUD (`apps/web/src/features/hud`)

Files:

```
apps/web/src/features/hud/hud.ts           Hud class: DOM built once, update(ctx) at 12 Hz, F3 debug panel
apps/web/src/features/hud/hud.css          imported by hud.ts (Vite)
apps/web/src/features/hud/strings.ts       prebuilt string tables: INT_STR[0..9999], PCT_SCALE[0..100] ("scaleX(0.37)"), YOU_NAME, BOT_NAME[8] ("BOT 3"), HUMAN_NAME[8] ("P3"); count() (≤ 999 999)
apps/web/src/features/hud/killfeed.ts      5 pooled rows, filled from Kill events
apps/web/src/features/overlay/fatal-overlay.ts  error overlay + reload button (onFatal)
```

```ts
export class Hud {
  constructor(root: HTMLElement, localPlayer: number);
  /** Called every frame from onFrame; internally returns at once unless >= 80 ms since the last update. */
  frame(ctx: FrameContext, render: RenderStats): void;
  /** Drains ctx.events every frame (not throttled) so the killfeed does not miss events. */
  toggleDebug(): void;
  dispose(): void;
}
```

Shows: own HP bar (`transform` from `PCT_SCALE`), respawn countdown (ticks → seconds via `INT_STR`),
scoreboard 8 rows (kills/deaths; row highlight for the local player; the name is `You`, `BOT n` when the frame's
player flags have `PLAYER_BOT`, else `Pn`, n = slot + 1; a slot without `PLAYER_CONNECTED` hides its row; online
matches fill free slots with bots, server.md D11), killfeed (5 rows, 4 s each), debug panel
(F3): FPS, frame p50/p95, tick avg/max µs, tier, backend, draw calls, triangles, visible/total, torn/stale/lost,
ticks dropped, snaps skipped.

Rules: every DOM node created in the constructor; an element's `textContent`/`style` is written only when its
cached value changed; numbers are formatted only through the tables (values above the table clamp to its
max). Exception: the debug panel's visible/total go to 999 999 (`count()`): above 9999 it joins an `INT_STR`
entry with a zero-padded 3-digit one, which allocates, at HUD rate and only while the panel is open. Killfeed text is concatenated on a Kill event (rare; accepted exception).
Budget: ≤ 1 ms on an update frame, ≈ 0 ms otherwise.

---

## 12. `apps/web` wiring and `pnpm gen renderer --keep`

### 12.1 Web files

```
apps/web/package.json                    deps: @repo/engine, @repo/contract, @repo/renderer-three, @repo/renderer-pixi
apps/web/vite.config.ts                  + worker: { format: 'es' }; build.target es2022; isolation headers kept
                                         + a `preview:noisolation` mode (env flag) without COOP/COEP for tier B tests
apps/web/index.html                      #game canvas + #hud root
apps/web/src/main.ts                     start()
apps/web/src/app/start.ts                reads query (?tier, ?renderer, ?backend, ?deco), createEngine, wires features
apps/web/src/app/renderer.ts             loadRenderer(search): Promise<RendererAdapter>  (gen markers, 12.2)
apps/web/src/app/config.ts               SimConfig defaults (seed from query or 1, decoCount 50_000, tickHz 60, botMask 0xFE)
apps/web/src/features/arena-camera/follow-camera.ts   FollowCamera: smooth follow of own interpolated pose
apps/web/src/features/controls/bindings.ts + controls.ts
apps/web/src/features/hud/*              §11
```

`onFrame(ctx)` in `start.ts`, in order: read own pose from `ctx.pair` (prev/curr pose of slot `localPlayer`,
interpolated with `ctx.pair.alpha`, same rule as the shader) → `followCamera.update(x, y, frameMs)` →
`renderer.setCamera(cam)` → `renderer.viewRect(rect)` → `engine.setCullRect(rect.cx, rect.cy, rect.halfW + 4,
rect.halfH + 4)` (margin 4 u) → `renderer.screenToWorld(pointer, aim)` → `engine.input.sample(aim…, x, y)` →
`hud.frame(ctx, stats)`. Resize via `ResizeObserver` on the canvas → `renderer.resize`.

Renderer default: `3d` (`2d` when the page starts in touch mode, §9.5); `?renderer=2d|3d` picks one while both exist. Each is a separate dynamic-import chunk,
so a page loads one renderer (v4 principle 6 holds at runtime; `--keep` makes it hold in the repo).
`vite.config.ts` also puts `three.core.js` in its own `three-core` chunk (only the 3D chunk imports it); the
`three.webgpu.js` chunk stays over Vite's 500 kB warning because it is a single module.

### 12.2 `pnpm gen renderer --keep 2d|3d`

Files: `scripts/gen/gen.mjs` (dispatcher: `pnpm gen <target> [...]`; `targets/` per target),
`scripts/gen/targets/renderer.mjs`, root `package.json` `"gen": "node scripts/gen/gen.mjs"`.

Marker convention in source files (and only these files carry markers):

```ts
// gen:renderer-3d:begin
import('@repo/renderer-three').then((m) => m.createThreeRenderer())
// gen:renderer-3d:end
```

`apps/web/src/app/renderer.ts` has one block per renderer and a `// gen:renderer-select:begin/end` block with
the `?renderer=` switch. Markers are also used in `apps/web/src/app/start.ts` if it mentions a kind.

Steps of `--keep 2d` (mirror for 3d):

1. Refuse when `git status --porcelain` is non-empty (unless `--force`); `--dry-run` prints every step.
2. Delete `packages/renderer-three/`.
3. Remove `@repo/renderer-three` from `apps/web/package.json` dependencies.
4. In each marked file: drop the `renderer-3d` blocks, keep the `renderer-2d` block contents, replace the
   `renderer-select` block with the static call of the kept one; strip the kept block's marker lines.
5. Remove renderer-specific entries in `.prettierignore`, `eslint.config.mjs`, `.ls-lint.yml`, `turbo.json` if any
   (each listed in a `REFS` table in the script; the script fails if a listed file no longer has the expected line,
   so stale tables are caught).
6. `pnpm install` (lockfile update), then print `run pnpm check && pnpm --filter web build`.
7. Idempotent: `--keep 2d` when `renderer-three` is already gone prints "already 2d only" and exits 0;
   asking to keep the removed one fails with a clear message.

---

## 13. Implementation chunks

Each chunk is one PR-sized task for one worker, done = §0.1. Suggested model/effort follows the global worker
preferences (opus: design, wiring, concurrency; sonnet: modules and screens; haiku: exact fixes). Dependencies
are hard (the code does not compile without them).

### M1

| # | Chunk | Deps | Files (§) | Model / effort |
|---|---|---|---|---|
| 1 | **Math + lints.** `rb_sim_math` full API (2.2), clippy.toml additions, check-structure usize-field and mul_add rules (2.3), libm workspace pin | — | §2 | sonnet / medium |
| 2 | **RNG.** `Pcg32` + streams (3.2) | — | §3 | haiku / low |
| 3 | **Contract derive.** `layout.rs` traits + const fnv fns (4.2), `#[derive(Layout)]` and `#[derive(ContractEnum)]` with every compile_error rule (4.3) | — | §4.1–4.3 | opus / high |
| 4 | **Contract types + registry.** All structs/enums/consts (4.4), `REGISTRY`, `CONTRACT_FINGERPRINT`, `slot_layout` (4.5) | 3 | §4.4–4.5 | sonnet / medium |
| 5 | **Codegen bin + @repo/contract.** `rb_bin_contract_gen` (5.1), generated `layout.ts` (5.2), hand-written views and `packCommand*` (5.3), committed `contract.fingerprint`, `generate:contract`, `check.mjs` `contract-gen` step, GAME_BINS entry, `.gitignore`/`.prettierignore`/eslint ignores | 4 | §5 | sonnet / high |
| 6 | **World skeleton.** config + Tuning (6.2), arena map, SoA structs (6.3), `World::new` incl. deco init, `apply` + `Join`/`Leave`, read accessors, `state_hash` (6.6); `tick()` runs prologue/epilogue only | 1, 2, 4 | §6.1–6.4, 6.6 | sonnet / high |
| 7 | **Arena rules.** systems 1–6 of 6.5 (bots, movement + wall collide, fire, projectiles, hits, respawn) with events | 6 | §6.5 | opus / high |
| 8 | **Decorations system** (6.5 row 7) in range passes written for autovectorization; finalize the pipeline order | 6 | §6.5, 6.7 | sonnet / medium |

### M2

| # | Chunk | Deps | Files (§) | Model / effort |
|---|---|---|---|---|
| 9 | **bins/wasm.** `Sim` API (7.2), `InputMerger` (7.3), `SnapshotWriter` with culling and static-deco write-once (7.4), static image (7.5), `.cargo/config.toml`, `build-wasm.mjs`, turbo `build:wasm`, `@repo/sim-wasm` package (7.6) incl. parity tsconfig | 5, 7, 8 | §7 | opus / high |
| 10 | **Engine shared core.** `sab-layout.ts`, `SlotRingWriter/Reader` with the exact protocols of 8.2, input ring, event ring (8.3), `protocol.ts`, `detectTier` | 5 | §8.1–8.3 | opus / high |
| 11 | **Engine tier A.** `SimRunner`, `FixedStep`, `sim-worker.ts` (tier A path), `worker-host.ts`, `ring-source.ts` + `selectPair` (M2: `renderTick = +∞`), `engine.ts` frame pipeline, `adapter.ts` types, `FrameStats`, contract assert on ready | 9, 10 | §8.4–8.7 | opus / high |
| 12 | **Input.** actions, bindings, `KeyboardMouseDevice`, `InputSampler`, tier-A sink (9) | 10 | §9 | sonnet / medium |
| 13 | **renderer-three.** All files of 10.1, upload policy + ping-pong, TSL material, camera rig; record the uvec4 attribute finding in decisions | 11 | §8.7, §10.1 | opus / high |
| 14 | **Web wiring.** `start.ts`, `renderer.ts` with gen markers (3d block only for now), config, follow camera, controls, fatal overlay, vite worker config; 50k deco runs on `pnpm --filter web dev` | 11, 12, 13 | §12.1 | sonnet / medium |

### M2b

| # | Chunk | Deps | Files (§) | Model / effort |
|---|---|---|---|---|
| 15 | **renderer-pixi.** All files of 10.2; add its `gen:renderer-2d` block and the `?renderer=` select block in `renderer.ts` | 14 | §10.2 | sonnet / high |
| 16 | **`pnpm gen renderer --keep`.** `scripts/gen/gen.mjs`, `targets/renderer.mjs` (12.2). Verify by hand in a scratch copy of the repo (`git worktree add`), both directions, then delete the scratch worktree; do not commit a removal | 15 | §12.2 | sonnet / medium |

### M3

| # | Chunk | Deps | Files (§) | Model / effort |
|---|---|---|---|---|
| 17 | **Clock + interpolation.** `SimClock`, epoch seqlock in worker/control block, `renderTick` in `selectPair`, RESYNC handling, `visibility` pause/resume in worker, hidden-tab path end to end | 11 | §8.4–8.5 | opus / high |
| 18 | **Tier B.** worker pool + `frame`/`return`/`input`/`epoch` messages, `pool-source.ts`, tier-B input sink, `preview:noisolation` mode | 17 | §8.4–8.5, 9.3, 12.1 | opus / high |
| 19 | **Tier D.** `inline-host.ts`, plain-ArrayBuffer ring, `stepTicks`, `?tier=` override | 17 | §8.5 | sonnet / medium |
| 20 | **HUD.** `Hud`, string tables, killfeed, debug panel, wired into `onFrame` | 14, 17 | §11 | sonnet / medium |

Parallel lanes: {1, 2, 3} start together; 6 needs 1, 2, 4; 7 ∥ 8; 10 can start once 5 is merged (in parallel
with 6–9); 12 ∥ 13 after 11; 18 ∥ 19 ∥ 20 after 17.

---

## 14. Test and bench tickets (after the chunks)

| # | Ticket | What it proves | Covers |
|---|---|---|---|
| T1 | `rb_sim_math` + `rb_sim_rng` unit tests: golden values of libm calls (bit-exact constants), `wrap_angle`/`angle_diff` edges, PCG reference sequence, `below` range | wrapper and RNG are stable | 1, 2 |
| T2 | Contract tests: offsets/sizes of every struct, derive rejects bad input (`trybuild` dev-dep, or compile-fail doc tests), fingerprint stable across runs, `check-contract` rule table (4.6) via a temp fingerprint file, generated `layout.ts` snapshot | contract and codegen | 3, 4, 5 |
| T3 | World rules tests: movement clamp and wall push-out, fire cooldown, projectile life, hit/kill/score, respawn + invuln, bot determinism, command validation; `determinism.rs` (two runs, same hash every tick); replay golden (seed + scripted commands → committed hash at tick 600) | rules and determinism | 6, 7, 8 |
| T4 | No-alloc tests: counting `#[global_allocator]` in a test binary; warm up 60 ticks, then 600 × `world.tick()` and 600 × (`Sim::step` + `write_snapshot`) natively, assert 0 allocations | §0.2 Rust | 6–9 |
| T5 | Criterion benches: `world_tick_50k`, `state_hash_50k`, `snapshot_write_50k`; record baselines in `docs/performance.md` | §6.7, §7.4 budgets | 6–9 |
| T6 | Vitest: `SlotRing` protocol (scripted interleavings in one thread + a 2-thread stress with `worker_threads` and a SAB, 1 M frames, assert `torn == 0` and no read of a slot in WRITING), input/event rings incl. wrap and overflow, `selectPair` table, `SimClock` math, `packInput` parity with Rust fixtures | §8.2–8.5, §9 | 10, 11, 17 |
| T7 | Playwright smoke: tier A (default preview), tier B (`preview:noisolation`), tier D (`?tier=D`), both renderers, WebGL2 forced; no console errors, first frame < 3 s locally, contract assert passes, hidden-tab → visible snaps without errors | M2/M3 criteria | 11–20 |
| T8 | Playwright perf: 50k deco, 20 s, both renderers: FPS ≥ 60 desktop, main frame p95 ≤ 6 ms (`performance.measure` marks), draw calls within plan, engine `torn == 0`; heap stable (CDP `HeapProfiler` sampling: no growth trend after warm-up in tier A/D) | §0.2 TS, §14.1 v4 | 13–15, 20 |
| T9 | `pnpm gen renderer --keep` test: copies the repo to a temp dir, runs both directions, asserts `pnpm check` + `vite build` pass and no marker remains | §12.2 | 16 |
| T10 | Native ↔ wasm hash (M4 overlap, may move there): run the T3 replay in wasm under Node, compare with native | v4 §8 commitment | 9 |
| T11 | `bench-gate.mjs` baseline wiring for T5 + T8 numbers (gate stays `workflow_dispatch` only) | v4 §11 | T5, T8 |

---

## 15. Risks to verify inside the chunks

| Risk | Chunk | Fallback |
|---|---|---|
| TSL / three WebGL backend rejects `Uint32` (`uvec4`) instanced attributes | 13 | float attributes + bitcast (`floatBitsToUint`), note in decisions |
| Pixi 8 GL backend cannot bind integer attributes | 15 | same bitcast fallback in GLSL 300 es |
| `bufferSubData`/`writeBuffer` reject SAB-backed views in some browser | 13, 15 | per-range staging copy (detected by a probe at init) |
| Nested `setTimeout` clamping makes 60 Hz uneven in a throttled worker | 11, 17 | catch-up (max 3) + RESYNC already handle it; measure in T8 |
| `offset_of!` in const context inside derive output needs Rust ≥ 1.77 | 3 | toolchain is stable (current); nothing to do unless pinned older |
| `--max-memory` too low for 65 536 deco | 9 | 64 MB is ~10× the need; raise in `.cargo/config.toml` |
| `wasm-opt` from npm `binaryen` lags the Rust wasm features | 9 | `--dev` path works without it; pin a binaryen that knows the features used |
