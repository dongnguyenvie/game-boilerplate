# Server spec: netcode, game server, matchmaking, client netcode, loadbot (M5 + M6)

> Design for implementation tasks. Source: `docs/web-game-boilerplate.md` (v4) §16, §3.2, §3.5, §8, §17 rows M5/M6.
> Rules: `docs/worker-rules.md`. Choices the main spec leaves open or changes are listed in §1 and recorded in
> `docs/decisions.md` ("Server spec (M5/M6)").
> Status: design only. Every type, signature and wire layout below is the contract an implementation task follows.
> If it is wrong, fix this file in the same PR and say so in the report.

Contents: §0 scope · §1 decisions · §2 sim API needed (flagged) · §3 process and thread model · §4 wire protocol ·
§5 crate specs · §6 concurrency rules · §7 allocation rules · §8 perf budget · §9 implementation chunks ·
§10 test, bench and load tickets · §11 open items.

---

## 0. Scope

| In scope (M5, M6) | Out of scope (later milestone) |
|---|---|
| `rb_sim_netcode`: input frames, relay frames, control messages, full-state transfer, quantize + delta codec + interest math, state-hash exchange, clock sync math, client prediction/rollback | Tick-log flush, checkpoints, `ReplayStore` upload (M7) |
| `rb_game_{ticket,room,shard,net,host,app}`, `bins/game` | Full drain test, blue/green, `MatchResultSink` → `bins/worker` → DB (M7; the port and a log adapter ship now) |
| WebSocket binary transport (`tokio-tungstenite`) | WebTransport, WebRTC (M11; the `Transport` trait leaves room) |
| `modules/matchmaking` served by `bins/api` (+ cron job in `bins/worker`) | Leaderboard, match history modules |
| Client netcode: Rust (`rb_sim_netcode::client`) + `bins/wasm` `net_*` exports + `@repo/engine` `NetClient` + `apps/web` lobby | Engine worker loop, slot ring, renderer (client spec, M2/M3) |
| `bins/loadbot` | Prometheus/Grafana deployment |

**Netcode modes.** The demo (8 players @ 60 Hz arena) uses **input relay + rollback** (§16.2). M6 also builds
**state sync + interest** (delta codec, grid, priority), run end to end as mode `arena8-sync` (the same world at 30 Hz).
The 100 players @ 20 Hz budget row (§16.6) is measured on the encoder with a synthetic 100-avatar crowd (B3), because
the client.md world is fixed at `MAX_PLAYERS = 8` (flag F3). In state-sync mode the client interpolates every entity;
own-entity prediction in that mode is a follow-up (§11).

---

## 1. Decisions this spec makes

Each is also an entry in `docs/decisions.md`.

| # | Decision | Why |
|---|---|---|
| D1 | The shard thread **never allocates or frees** after start. Rooms are built (`Box<Room>`) on the side runtime and adopted by the shard; closed rooms, failed rooms and replaced sessions are moved back out through the effects channel and dropped on the side runtime. | §3.2 "alloc ❌ trong loop" covers creation and teardown too; a `World` build or drop in the loop would stall every room of the shard. |
| D2 | Over WebSocket (reliable, ordered) the server treats **"accepted by `try_send`" as delivered**. Relay frames carry ticks `sent_upto+1..=t`; state-sync deltas are against the last value **sent** to that client. No ack round trip is needed for baselines. The ack field stays in the wire format for the datagram transport (M11), which will use the ack-based history ring. | The outbox is an mpsc (never overwritten), and WS never loses an accepted frame unless the connection dies (then the client resyncs). Removes per-client sent-packet rings. |
| D3 | `rtrb` cannot evict from the producer side, so on a full input ring the session **drops the incoming packet** (not the oldest) and counts it. The room drains the whole ring every tick, so a full ring (64 packets ≈ 1 s) means the shard stalled; input redundancy covers short gaps. | §16.1 says "drop oldest"; with SPSC only the consumer can pop. The effect is the same for the room. |
| D4 | Input redundancy defaults to **2** over WS (4 for datagrams later), sent in `Welcome`. | Over TCP redundancy only helps after a server-side drop; 8 extra bytes is enough. |
| D5 | When a shard falls behind by more than 3 ticks, the room **shifts its epoch** forward by the skipped wall-clock slots. Sim ticks are never skipped (determinism); clients re-converge via lead feedback. | "bỏ phần còn lại" (§16.1) must not drop sim ticks in relay mode. |
| D6 | WS library: **`tokio-tungstenite`** for server and loadbot (`Message::Binary(Bytes)` is zero-copy from the shard). `fastwebsockets` stays an option behind the `Transport` trait. | One library for both sides, client handshake built in, `Bytes` payloads. |
| D7 | Admin HTTP (`/metrics`, `/healthz`, `/readyz`) is a **hand-written HTTP/1.1 responder** on a tokio `TcpListener` in `rb_game_host`. | check-structure denies `hyper`/`axum` for every game crate and `bins/game`. |
| D8 | Game servers known to the API: a **static list** `MATCHMAKING_GAME_SERVERS=g1,g2` (each node has a stable id and address, §16.5); the API reads `game:srv:<id>` heartbeats through `rb_infra_cache`. | `Cache` has get/set/delete/incr only (no SCAN/sets). Agones or a registry is a later choice (§19 q6). |
| D9 | API ↔ game DTOs (`MatchSpecDto`, `ServerStatusDto`) live in **`rb_game_ticket::directory`** (serde derives only; each side serializes JSON with its own serde_json). | `rb_game_ticket` is the only game crate the API may use (§3.2). |
| D10 | `bins/loadbot` may depend on **`rb_game_ticket`** (`sign` feature): it mints tickets with a load-test key the node trusts, against a node running `GAME_DIRECTORY=dev`. check-structure: `GAME_BINS.loadbot.to += 'game/ticket'`. | Loadbot cannot speak JSON (serde_json denied) and must not need a running API to load a node. |
| D11 | Online worlds (server and client predicted world) run with **`deco_count = 0`**. Decor is not ticked on the server, not hashed, not saved and not replicated. The client's online decor is a separate local deco-only `World` (flag F1). **Bots fill the free slots of `arena8` and `arena8-sync`:** matchmaking writes `MatchSpecDto.bots` (bit i = slot i, the mode's slots the roster leaves empty); the room spawns them in its world of tick 0 (`bot_mask = connected_mask = bots`) and never lets a session join a bot slot. Bots are never in the relay `active` mask: every peer's world writes their `Input` itself (`systems::bots`), so no bot input is relayed. Clients learn the bots from the full state they load (relay) or the replica's player flags (state sync); the wire is unchanged. `duel` has no bots. | client.md puts decor in `World` and its hash; 50k decor costs ≈ 1.5 ms/tick and ≈ 2 MB per rollback copy. Bots: a solo player gets a match in ≈ 3 s, and the bot flags already travel in the state every client loads. |
| D12 | The room ticks from creation (first valid join); there is no separate lobby state in the room. Every join, including the first, receives a full state transfer at its join tick. Match phases (countdown, playing, ended) are sim state driven by `Join`/`Leave` commands. | One join path, always exercised. |
| D13 | `Room` and session timing share one `Arc<TickTimeline>` (atomic epoch, no lock) so the session task can answer `Ping` with the room's current fractional tick. | Pong must reflect D5 epoch shifts without a lock shared with the shard. |
| D14 | **No ts-rs for control messages.** The wasm decodes every server message; TS only moves bytes between the WebSocket and the wasm inbox/outbox. | client.md expected ts-rs to return in M5; with this split TS never sees a control struct. |

---

## 2. Sim API: what the server uses from `docs/specs/client.md`, plus four additions (flagged)

The server uses the sim surface `docs/specs/client.md` defines (§1, §4.4, §6), unchanged:

| From client.md | Used by the server as |
|---|---|
| `rb_sim_contract::MAX_PLAYERS = 8` | relay masks are `u8`; a room has ≤ 8 slots |
| `Command` (16 B: `head` kind+player, `buttons`, `move_xy` 2×i16, `aim` u16), `Command::{input, join, leave}`, `buttons::FIRE` | room builds `[Command]` per tick; netcode `InputFrame` (§5.1) maps to `Command::input` losslessly |
| `WorldConfig { seed, tick_hz (30\|60), deco_count, projectile_cap, bot_mask, connected_mask }` | `ModeSpec.world` |
| `World::new(cfg) -> Result`, `apply(&[Command])`, `tick()`, `tick_count()`, `tick_hz()`, `state_hash()` | room `step`, client `Predictor` |
| `World::players()`, `projectiles()` read accessors | state-sync quantization (§5.1 `fill_qframe`), match scores |
| `StateHasher` (FNV-1a 64 over u32 words, client.md §6.6) | hash exchange; `HashRing` stores `World::state_hash()` |

**Online world config.** Server and client both build the authoritative world with `deco_count = 0`. The mode
worlds have `bot_mask = 0`, `connected_mask = 0` (players enter only through `Command::join(p, false)` at a tick both
sides see); the room sets both masks to the match's bot slots (`RoomConfig::bots`, D11), so the bots are in the world
of tick 0. The client builds `online_world(mode)` (masks 0) only to `load` the room's full state, which holds the
bots' player flags and bot state; the masks are not part of the state or its hash, so all peers agree.
Decor would cost ≈ 1.5 ms per tick and ≈ 2 MB per rollback copy (client.md §6.7). With `deco_count = 0` it is
neither ticked on the server nor hashed or copied (D11). Online decor for render stress comes from a second,
local, deco-only `World` in the worker, never synced (flag F1).

**Four additions to `rb_sim_world` (chunk C0, flag F2).** client.md does not have these, and netcode needs them.
They are additive and alloc-free, and they do not change M1–M3 behavior:

```rust
impl World {
    /// A-1: full authoritative state for late join and resync: every field `state_hash` covers, in that order, as LE
    /// u32 words. `out` is cleared, then filled. It never grows past `state_size_max()` (the caller reserves once).
    pub fn state_size_max(&self) -> u32;
    pub fn save_into(&self, out: &mut Vec<u8>);
    /// A-2: replaces the state from `save_into` bytes of a world with the same `WorldConfig` (seed and counts are
    /// checked). Keeps capacity, no alloc. After load, state_hash() equals the saved world's.
    /// `load` checks all bytes before it stores any (they come from the network): on an error the world is
    /// unchanged. StateValue: a value no world can hold (owner >= 8, a broken free stack).
    pub fn load(&mut self, bytes: &[u8]) -> Result<(), WorldError /* + StateSize, StateConfig, StateValue */>;
    /// A-3: copies every field from a world with the same config (`copy_from_slice` per Vec, no alloc).
    /// Panics when the configs differ. `World::clone` keeps the capacities, so clones are valid targets.
    /// Rollback ring budget: ≤ 10 µs for an online world (8 players + 256 projectiles, no decor).
    pub fn copy_from(&mut self, other: &World);
}
/// A-4: bumped by hand on any change to gameplay rules or tuning (part of the Hello fingerprint, §4.1).
pub const RULES_VERSION: u32 = 1;
```

- `World: Send` (no `Rc`, no raw pointers). `tick` and `apply` are alloc-free after `new` (client.md §6.7).
- The room decides match end (`ModeSpec.match_ticks`, scores = `players().kills`), so no `outcome()` API is needed.
- State sync builds `QEntity` from `players()` (ids 0..8) and `projectiles()` (ids 8..8+cap, gen = `generation as u8`).
  The netcode function `fill_qframe(&World, &QuantConfig, &mut Vec<QEntity>)` does this, so no sim API is needed.

---

## 3. Process and thread model (§16.1)

```
 clients ──WS binary──► io runtime "game-io" (GAME_IO_THREADS, default 2)
                          listener task ─► per connection: reader task + writer task (rb_game_net)
                          admission (rb_game_host): ticket verify (sync) → router → directory (async, first join)
                              │ Inbound (Copy, ≤ 128 B)                  ▲ Bytes
   rtrb SPSC per player ──────┘ cap 64, full → drop incoming (D3)        │ tokio mpsc(4) per session, room try_send
                              ▼                                          │
 ┌── shard thread k (std::thread "game-shard-k", count = cores − io − side − 1, ≥ 1) ─┴──────────┐
 │ ctl: crossbeam bounded(1024) ShardCtl { Adopt, Join, Leave, Drain, Shutdown }                 │
 │ loop: handle ≤ 64 ctl msgs → for each room due: step (drain → jitter buffer → apply + tick)    │
 │       → publish (encode per client into arena → try_send) ; ≤ 3 catch-up ticks, then D5 shift  │
 │       → sleep to next deadline: recv_timeout(Δ − spin) then spin_loop                         │
 │ HdrHistogram owned by the shard; swapped every 1 s through the metrics pipe (no alloc)         │
 └──────────────┬───────────────────────────────────────────────────┬───────────────────────────┘
                │ crossbeam bounded(4096) Effect                    │ crossbeam bounded(2) ⇄ bounded(2) metrics
                ▼                                                   ▼
   side runtime "game-side" (GAME_SIDE_THREADS, default 1): effects pump (spawn_blocking) → dispatcher
     MatchEnded → MatchResultSink · RoomClosed/RoomFailed/DropSession → drop · Metrics → Prometheus text
     heartbeat task (2 s) → RoomDirectory · room builder (Box<Room>) for the router
 main thread: config, runtimes, shard spawn, signal wait, drain, join
```

### 3.1 Threads and who owns what

| Thread / task | Owns | Never does |
|---|---|---|
| main | config, runtimes, `ShardHandle`s | game work |
| io: listener | `TcpListener`, accept, WS handshake | await anything slow (directory lookups run inside the session task) |
| io: reader task (1 per conn) | `ConnRx`, `rtrb::Producer<Inbound>`, rate limiter, ctrl reply `mpsc::Sender` | block, lock anything the shard touches |
| io: writer task (1 per conn) | `ConnTx`, `mpsc::Receiver<Bytes>` (outbox), ctrl reply receiver | write unbounded (WS write buffer ≤ 256 KiB, write timeout 2 s) |
| shard k | `Vec<RoomSlot>` (capacity `max_rooms`), arena buffers, histograms | `.await`, lock, allocate, free, syscalls other than sleep/clock |
| side: effects pump | `crossbeam::Receiver<Effect>` (blocking recv in `spawn_blocking`) → `tokio::mpsc(4096)` | touch shard state |
| side: dispatcher, heartbeat, room builder | port calls (Redis, queue), `Box<Room>` construction, drops | run on the io runtime |

### 3.2 Queues and backpressure

| Queue | Type, capacity | Producer → consumer | When full |
|---|---|---|---|
| Input | `rtrb::RingBuffer<Inbound>`, 64 | reader task → room | Drop the incoming packet, `input_overflow += 1` (D3). Client redundancy covers it. |
| Outbox (snapshots, relay frames, control from room) | `tokio::sync::mpsc::channel::<Bytes>(4)` | room (`try_send`) → writer task | Drop the frame; `sent_upto` does not advance, so the next frame carries the missed ticks (D2). Continuous drops > 2 s (`kick_after_drop_ticks`) → `Kick{SlowConsumer}`, slot disconnected. Range > 16 ticks → full state resync. |
| Ctrl replies (Pong) | `tokio::sync::mpsc::channel::<Bytes>(8)` | reader → writer | Drop the Pong (client retries in 250 ms). |
| Shard ctl | `crossbeam_channel::bounded::<ShardCtl>(1024)` | host (io/side tasks, `try_send`) → shard | Reject the join with `Busy` (retry_after 500 ms); for `Adopt`, the router drops the built room and rejects. |
| Effects | `crossbeam_channel::bounded::<Effect>(4096)` | shard → side pump | `MatchEnded`: **never dropped**, kept in the room's pending slot and retried every tick. `RoomClosed`/`DropSession`/`RoomFailed`: kept in the shard's fixed retry array (cap 64) and retried; if that is full the shard keeps the item in place (room stays in a zombie slot). Counters/desync notices: dropped and counted. `LogChunk`: M7 (room keeps chunks up to a threshold, then marks the replay incomplete). |
| Metrics | `bounded(2)` full → side, `bounded(2)` empty → shard | ping-pong of 3 preallocated `Box<ShardMetrics>` | No spare returned: keep recording into the current set, skip the swap. |
| Effects → dispatcher | `tokio::sync::mpsc::channel::<Effect>(4096)` | pump (`blocking_send`) → dispatcher | Backpressure on the pump only (the shard side is already bounded). |

### 3.3 Tick timer (shard)

- `TickClock { epoch: Instant }`, `now_us() = epoch.elapsed().as_micros() as u64` (one `Instant` shared by host,
  sessions and shards).
- Deadline of tick `t` of a room: `epoch_us + phase_us + t * 1_000_000 / tick_hz` in integer math (`u64`), so
  non-integer `dt` (16 666.67 µs) never drifts. `TickTimeline` holds `epoch_us` (`AtomicU64`, already includes the phase).
- Sleep: `remaining = deadline − now`; if `remaining > spin_us` (default 250, 6000 on macOS: `DEFAULT_SPIN_US`) → `ctl_rx.recv_timeout(remaining − spin_us)`
  (wakes early on a control message, handles it, recomputes); else `std::hint::spin_loop()` until `now ≥ deadline`.
  With no rooms: `recv_timeout(10 ms)`.
- `PR_SET_TIMERSLACK = 1 ns` on Linux (via `nix::sys::prctl::set_timerslack(1)`; 0 would reset to 50 µs), applied by
  the thread-start hook from `bins/game`. `SCHED_FIFO` only with `GAME_SCHED_FIFO=true` (dedicated cores). Pinning
  only with `GAME_PIN_CORES=true` (static CPU manager + Guaranteed QoS on Kubernetes). No CPU limits.
- Phase stagger: a new room's phase is `(room_seq % 8) * period / 8` within one period, so encode and send of rooms of
  one shard do not land together.
- Catch-up: when `now ≥ deadline`, run up to `max_catch_up` (3) ticks back to back. If still behind, `skipped =
  floor((now − deadline) / period)`; `timeline.shift(skipped)` (D5), `ticks_dropped += skipped`, rate-limited warn.

---

## 4. Wire protocol

One WebSocket **binary** message = one protocol message. Text frames are a protocol error. All integers
little-endian. No `usize`/`isize` anywhere on the wire (§8).

### 4.1 Message tags (byte 0)

| Tag | Name | Dir | Body | Max size |
|---|---|---|---|---|
| `0x01` | `Hello` | C→S | postcard | 1024 |
| `0x02` | `Welcome` | S→C | postcard | 512 |
| `0x03` | `Reject` | S→C | postcard | 32 |
| `0x04` | `Ping` | C→S | postcard | 16 |
| `0x05` | `Pong` | S→C | postcard | 32 |
| `0x06` | `Leave` | C→S | postcard (empty struct) | 8 |
| `0x07` | `Kick` | S→C | postcard | 16 |
| `0x08` | `ResyncRequest` | C→S | postcard | 32 |
| `0x09` | `StateChunk` | S→C | postcard (borrowed bytes) | 8 192 + 32 |
| `0x0A` | `MatchEvent` | S→C | postcard | 128 |
| `0x40` | `Input` | C→S | fixed layout (§4.3) | 10 + 8·8 = 74 |
| `0x41` | `Relay` | S→C | header + bit-packed tick blocks (§4.4) | 25 + 16·72 = 1 177 |
| `0x42` | `StateDelta` | S→C | header + bit-packed entity records (§4.6) | `byte_budget` (default 1 200) |

Tags `0x0B..=0x3F` and `0x43..=0x7F` are reserved; unknown tag → `Kick{Protocol}`. The session enforces the per-tag max
size before decoding. Inbound limit for the socket: `max_message_size = max_frame_size = 1024`.

`NET_PROTO_VERSION: u16 = 1` in `rb_sim_netcode`; bump on any wire change. `Hello.fingerprint` is
`net_fingerprint() = mix(rb_sim_contract::CONTRACT_FINGERPRINT, rb_sim_netcode::WIRE_FINGERPRINT,
rb_sim_world::RULES_VERSION)`. `WIRE_FINGERPRINT` is a hand-maintained const that changes with every layout change
and is checked by golden vectors in T1. `RULES_VERSION: u32` is a const bumped on any gameplay change (addition A-4,
§2). Two builds with different rules never share a room.

### 4.2 Control messages (postcard 1.x, `default-features = false`)

```rust
pub struct Hello<'a> { pub proto: u16, pub fingerprint: u64, #[serde(borrow)] pub ticket: &'a [u8],
                       pub resume_tick: Option<u32>, pub build: u32 }
pub struct Welcome { pub proto: u16, pub session: u64, pub slot: u8, pub mode: NetMode, pub tick_hz: u16,
                     pub server_tick: u32,            // room tick at send time
                     pub state_tick: u32,             // the StateChunk sequence that follows is the state after this tick
                     pub state_len: u32,              // 0 = session resume: no state, the relay starts at state_tick + 1 pub seed: u64, pub world_cfg: u16 /*mode id*/,
                     pub input_redundancy: u8, pub max_predict: u8, pub hash_every: u16,
                     pub roster_len: u8, pub roster: [RosterEntry; 8] }   // relay: ≤ 8 entries; state sync: own entry only
pub struct RosterEntry { pub slot: u8, pub user_id: [u8; 16], pub connected: bool }
pub enum  NetMode { Relay, StateSync }
pub struct Reject { pub code: RejectCode, pub retry_after_ms: u32 }
pub enum  RejectCode { ProtoMismatch, FingerprintMismatch, BadTicket, TicketExpired, WrongServer, MatchNotFound,
                       MatchEnded, SlotTaken, Draining, Busy, RateLimited, Internal }
pub struct Ping { pub client_us: u32 }                          // client clock, wraps
pub struct Pong { pub client_us: u32, pub server_tick_q8: u32 } // room tick × 256 at reply time
pub struct Leave {}
pub struct Kick { pub reason: KickReason }
pub enum  KickReason { SlowConsumer, Replaced, Idle, Protocol, RateLimited, MatchEnded, RoomFailed, ServerShutdown }
pub struct ResyncRequest { pub reason: ResyncReason, pub tick: u32, pub client_hash: u64 }
pub enum  ResyncReason { Desync, Gap, Decode }
pub struct StateChunk<'a> { pub state_tick: u32, pub total_len: u32, pub offset: u32, #[serde(borrow)] pub bytes: &'a [u8] }
pub enum  MatchEvent { PlayerConnected { slot: u8 }, PlayerDisconnected { slot: u8 },
                       Ended { tick: u32, winner: Option<u8>, scores: [u32; 8] } }   // scores = kills
```

- Encode with `postcard::to_slice` after the tag byte (no alloc); decode with `postcard::from_bytes` (borrowing).
- Postcard enum discriminants are varints in declaration order: **append only**, never reorder.

### 4.3 `Input` (C→S, fixed layout)

```
off  size  field
0    1     tag = 0x40
1    4     newest_tick u32       tick of frames[0]
5    4     ack_tick u32          relay: newest Relay tick received; state sync: newest StateDelta tick received
9    1     count u8              1..=8 (Welcome.input_redundancy, more is accepted)
10   8·n   frames[i]             InputFrame for tick newest_tick − i (newest first)
InputFrame: buttons u16 · move_x i16 · move_y i16 · aim u16   (= Command::input fields, client.md §4.4)
```

Validation (reader task, before the ring): length `== 10 + 8·count`, `1 ≤ count ≤ 8`, `newest_tick ≥ count − 1`
(else protocol kick). `sanitize()` masks `buttons & BUTTONS_DEFINED` (`buttons::FIRE` today) and clamps −32768 to
−32767. The room converts with `Command::input(slot, buttons as u32, move_x, move_y, aim)`.

### 4.4 `Relay` (S→C)

Header (byte-aligned):

```
off  size  field
0    1     tag = 0x41
1    4     newest_tick u32       last tick in this frame (T)
5    1     count u8              ticks in this frame: T−count+1 ..= T, 1..=16
6    4     ack_input_tick u32    newest input tick received from this client
10   2     lead_100us i16        input lead feedback, units of 100 µs, saturating (§5.10.3)
12   1     flags u8              bit0 has_hash · bit1 input_overflow seen · bits 2–7 zero
13   4+8   [has_hash] hash_tick u32, hash u64
then count tick blocks, oldest first, each byte-aligned
```

Tick block (bit-packed LSB-first, padded to a byte; `prev` = the inputs applied at the previous tick, which the client
already has: D2 guarantees tick `T−count` was delivered or was the join state tick):

```
active      8 bits   slot mask of human players present in the world at this tick (bots never: D11)
sys_count   2 bits   0..=3 system commands applied at this tick, before inputs
  sys[i]    kind 2 bits (0 Join, 1 Leave, 2–3 reserved) · slot 3 bits · param 8 bits (Join: bit 0 = bot)
for each slot in `active`, ascending:
  same      1 bit    1 = identical to prev input of this slot (prev of a newly active slot = InputFrame::default())
  [!same]   buttons 16 · move_x 16 · move_y 16 · aim 16           (64 bits)
pad to byte
```

Max block = 8 + 2 + 3·13 + 8·65 = 569 bits → **72 bytes** (`TICK_BLOCK_MAX`). Typical: 2–4 bytes when inputs do not
change, ~34 bytes when four players change input. The block depends only on (tick, prev), so the room encodes it
**once per tick** and copies it into every client's frame.

Commands for tick t, in this order: system commands (as listed), then `Command::Input` for each active slot ascending.
The client builds the identical `[Command]` and calls `apply` + `tick`.

`has_hash`: set when the frame covers a tick `h` with `h % hash_every == 0` (default 30): the newest such tick and its
`state_hash()` after tick h.

### 4.5 Full-state transfer (`StateChunk`)

`World::save_into` bytes, split into chunks of ≤ 8 192 bytes, sent in order right after `Welcome` (join) or after a
resync. The room sends ≤ 4 chunks per client per tick. The client buffers `Relay` frames that arrive during the transfer
(their first tick is `state_tick + 1`). Compression: none in M5/M6 (arena state is a few KB; note in §11).

### 4.6 `StateDelta` (S→C, state-sync mode)

Header (byte-aligned): `tag u8 · tick u32 · ack_input_tick u32 · lead_100us i16 · own_id u16 (0xFFFF = none) · count u16`
(15 bytes), then `count` entity records bit-packed, padded to a byte.

Quantization (`QuantConfig`, per mode; defaults sized for a 4 096-unit world, and the arena8-sync arena is ±50 units):

| Field | Bits | Encoding |
|---|---|---|
| id | 12 | replicated id (≤ 4 096) |
| x, y | 18 each | `round((p − world_min) · 64)`, 1/64 unit, arena ≤ 4 096 units |
| vx, vy | 12 each | `round(v · 16)` zigzag, ±128 u/s |
| rot | 10 | `round(rot / τ · 1024) & 1023` |
| hp | 8 | as is |
| flags | 8 | as is |
| kind, gen | 8 each | as is |

Entity record (baseline = the last `QEntity` sent to this client for this id, D2):

```
id 12
op 2           0 = full (no baseline, gen or kind changed), 1 = delta, 2 = remove (destroyed or left interest), 3 reserved
[full]   gen 8 · kind 8 · x 18 · y 18 · vx 12 · vy 12 · rot 10 · hp 8 · flags 8         (= 116 bits with id/op)
[delta]  pos 1 [ small 1 [ dx 8 zz · dy 8 zz ] else [ x 18 · y 18 ] ]
         vel 1 [ vx 12 · vy 12 ] · rot 1 [ rot 10 ] · hp 1 [ hp 8 ] · flags 1 [ flags 8 ]
```

Entities are written in priority order (§5.3.6); the client applies them in any order. Unchanged entities are never
written. `byte_budget` per client per tick: default 600 bytes (≈ 10 Mbit/s per room at 100 × 20 Hz, §16.6; the
arena8-sync world, 8 players and ≤ 256 projectiles, rarely reaches it).

### 4.7 Join ticket (opaque to the client)

```
off  size  field
0    1     version = 1
1    1     kid u8                key id (rotation, ≤ 8 trusted keys on a node)
2    2     body_len u16
4    n     body: postcard TicketBody
4+n  64    Ed25519 signature over  b"rbgt1" ‖ version ‖ kid ‖ body_len ‖ body
TicketBody { match_id: [u8;16], user_id: [u8;16], slot: u8, server_id: &str (≤ 32 B), exp_unix_ms: u64, nonce: u64 }
```

Max 256 bytes. The API returns it base64url (no padding) in JSON; the client decodes it to bytes for `Hello.ticket`.
Expiry 30 s. A ticket for a slot that already has a connected session **replaces** it (reconnect): the old session gets
`Kick{Replaced}`. Ticket theft within 30 s is mitigated by TLS and short expiry; single-use enforcement is not done.

### 4.8 Directory keys (Redis through `rb_infra_cache`, JSON values)

| Key | Writer | TTL | Value (`rb_game_ticket::directory`) |
|---|---|---|---|
| `game:match:<match_id>` | API (matchmaking) | 15 min | `MatchSpecDto { match_id, mode, seed, server_id, roster: [{slot, user_id}], bots (u8 slot mask, default 0, D11), created_unix_ms }` |
| `game:srv:<server_id>` | game node heartbeat (2 s) | 6 s | `ServerStatusDto { server_id, region, public_url, proto, rooms, capacity, players, draining, updated_unix_ms }` |

---

## 5. Crate specs

Layout per crate: files, public types and signatures, concurrency, allocation, perf. Dependencies follow
check-structure `GAME_RULES` (room → sim; shard → sim, room; net → sim; host → sim, room, shard, net, ticket; app →
those + safe infra; ticket → none).

New workspace dependencies (exact pins, current on 2026-11-27; re-check at implementation):
`postcard =1.2.0` (`default-features = false`), `ed25519-dalek =2.2.0` (`default-features = false`, `features =
["std", "zeroize"]`, no `rand_core`), `bytes =1.12.1` (already in the lock), `rtrb =0.4.1`, `crossbeam-channel =0.5.17`
(already in the lock), `hdrhistogram =7.6.0` (`default-features = false`), `tokio-tungstenite =0.30.0`,
`tikv-jemallocator =0.7.0`, `core_affinity =0.8.3`, `nix =0.32.0` (`features = ["process"]`, Linux only),
`thread-priority =3.1.1`, `lexopt` (loadbot args; pin current). If `cargo tree -p rb_sim_netcode --target
wasm32-unknown-unknown` lists new transitive crates (postcard pulls `cobs`), add them to `SIM_TRANSITIVE_ALLOWED`
in the same PR.

### 5.1 `rb_sim_netcode` (`crates/sim/netcode`, layer 2: depends on contract, world)

No I/O, no clock reads, no threads, no HashMap. Compiles for wasm32 (client) and native (room, loadbot).

| File | Contents |
|---|---|
| `src/lib.rs` | `NET_PROTO_VERSION`, `WIRE_FINGERPRINT`, re-exports |
| `src/ids.rs` | `MatchId([u8; 16])`, `SessionId(u64)` (Copy, Eq, Hash, Debug) |
| `src/error.rs` | `DecodeError` (Copy enum: `Truncated, BadTag, BadLength, BadValue, Postcard, MissingBaseline`), `EncodeError { Overflow }` |
| `src/bits.rs` | `BitWriter`, `BitReader` |
| `src/msg.rs` | `MsgTag`, control structs (§4.2), `encode_control`, `decode_control`, `peek_tag` |
| `src/input.rs` | `InputPacket`, `Inbound`, `encode_input`, `decode_input`, `sanitize` |
| `src/relay.rs` | `TickInputs`, `SysCmd`, `EncodedBlock`, `encode_tick_block`, `RelayHeader`, `write_relay`, `RelayReader`, `to_commands` |
| `src/state.rs` | `chunk_state` iterator, `StateAssembler` |
| `src/hash.rs` | `HashRing` (tick → hash, 64 entries), `HashCheck` |
| `src/timeline.rs` | `TickTimeline` (atomic epoch, tick ↔ µs math) |
| `src/quant.rs` | `QuantConfig`, `QEntity`, `quantize`, `dequantize` |
| `src/delta.rs` | `DeltaWriter`, `DeltaReader`, record codec (§4.6) |
| `src/interest.rs` | `Grid` (counting-sort uniform grid), `select_top` (priority selection under a byte budget) |
| `src/sync.rs` | `SyncEncoder`, `SyncClientState`: the per-client state-sync steps of §5.3.5, world-agnostic (input `&[QEntity]` + view center) |
| `src/testkit.rs` (feature `testkit`) | `Crowd`: synthetic N avatars + M entities moving deterministically, for B3 and T1 |
| `src/clock.rs` | `ClockSync`, `LeadController` (client math) |
| `src/client/mod.rs` | `ClientSession` (protocol state machine) |
| `src/client/predict.rs` | `Predictor` (rollback) |
| `src/client/replica.rs` | `Replica` + interpolation buffer (state-sync client) |

Key signatures:

```rust
// bits.rs: LSB-first in a u64 accumulator, flushed little-endian; sticky error (no Result per call).
pub struct BitWriter<'a> { /* buf: &'a mut [u8], acc: u64, acc_bits: u32, pos: usize, overflow: bool */ }
impl<'a> BitWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self;
    pub fn put(&mut self, value: u32, bits: u32);        // 1..=32 bits; debug_assert value < 2^bits
    pub fn put_bool(&mut self, b: bool);
    pub fn put_zigzag(&mut self, v: i32, bits: u32);
    pub fn align(&mut self);                             // pad to byte
    pub fn finish(self) -> Result<usize, EncodeError>;   // bytes written
}
pub struct BitReader<'a> { /* … overrun: bool */ }
impl<'a> BitReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self;
    pub fn get(&mut self, bits: u32) -> u32;             // 0 after the end, sets overrun
    pub fn get_bool(&mut self) -> bool;
    pub fn get_zigzag(&mut self, bits: u32) -> i32;
    pub fn align(&mut self);
    pub fn byte_pos(&self) -> usize;
    pub fn finish(&self) -> Result<(), DecodeError>;     // Truncated if overrun
}

// input.rs
/// One player's input for one tick on the wire: 8 bytes, every bit defined, the fields of `Command::input`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputFrame { pub buttons: u16, pub move_x: i16, pub move_y: i16, pub aim: u16 }
pub const BUTTONS_DEFINED: u16 = rb_sim_contract::buttons::FIRE as u16;
impl InputFrame {
    pub fn to_command(self, slot: u8) -> Command;        // Command::input(slot, buttons as u32, move_x, move_y, aim)
    pub fn from_command(c: &Command) -> InputFrame;     // for Input commands; used by the client's local input
}
pub const MAX_REDUNDANCY: usize = 8;
#[derive(Clone, Copy)]
pub struct InputPacket { pub newest_tick: u32, pub ack_tick: u32, pub count: u8,
                         pub frames: [InputFrame; MAX_REDUNDANCY], pub recv_us: u64 }
#[derive(Clone, Copy)]
pub enum Inbound { Input(InputPacket), Resync(ResyncRequest), Leave }
pub fn encode_input(out: &mut [u8], newest_tick: u32, ack_tick: u32, frames: &[InputFrame]) -> Result<usize, EncodeError>;
pub fn decode_input(msg: &[u8], recv_us: u64) -> Result<InputPacket, DecodeError>;   // validates + sanitizes
pub fn sanitize(f: InputFrame) -> InputFrame;

// relay.rs
pub const MAX_FRAME_TICKS: u32 = 16;
pub const TICK_BLOCK_MAX: usize = 72;
#[derive(Clone, Copy, Default)]
pub struct TickInputs { pub tick: u32, pub active: u8, pub inputs: [InputFrame; 8], pub sys_len: u8, pub sys: [SysCmd; 3] }
#[derive(Clone, Copy)]
pub enum SysCmd { Join { slot: u8, bot: bool }, Leave { slot: u8 } }   // → Command::join / Command::leave
#[derive(Clone, Copy)]
pub struct EncodedBlock { pub len: u8, pub bytes: [u8; TICK_BLOCK_MAX] }
pub fn encode_tick_block(cur: &TickInputs, prev: &TickInputs, out: &mut EncodedBlock);
pub struct RelayHeader { pub newest_tick: u32, pub count: u8, pub ack_input_tick: u32, pub lead_100us: i16,
                         pub overflow: bool, pub hash: Option<(u32, u64)> }
pub fn write_relay<'b>(out: &mut [u8], h: &RelayHeader, blocks: impl Iterator<Item = &'b EncodedBlock>) -> Result<usize, EncodeError>;
pub struct RelayReader<'a> { /* header + BitReader over the blocks */ }
impl<'a> RelayReader<'a> {
    pub fn new(msg: &'a [u8]) -> Result<(RelayHeader, Self), DecodeError>;
    /// Decodes the next tick block; `prev` is the previous tick's inputs (from the client's history).
    pub fn next_block(&mut self, prev: &TickInputs, out: &mut TickInputs) -> Result<bool, DecodeError>;
}
/// The canonical command order (§4.4), into a stack buffer. Returns the count.
pub fn to_commands(t: &TickInputs, out: &mut [Command; 11]) -> usize;

// state.rs
pub const STATE_CHUNK_MAX: usize = 8 * 1024;
pub fn chunk_state(state: &[u8]) -> impl Iterator<Item = (u32 /*offset*/, &[u8])>;
pub struct StateAssembler { /* buf: Vec<u8> reserved to Welcome.state_len, tick, got */ }
impl StateAssembler {
    pub fn begin(&mut self, state_tick: u32, total_len: u32);          // reuses buf capacity
    pub fn push(&mut self, c: &StateChunk) -> Result<Option<&[u8]>, DecodeError>; // Some(state) when complete
}

// timeline.rs (shared by room and session, D13)
pub struct TickTimeline { epoch_us: AtomicU64, hz: u16 }
impl TickTimeline {
    pub fn new(epoch_us: u64, hz: u16) -> Self;
    pub fn deadline_us(&self, tick: u32) -> u64;          // epoch + tick·1e6/hz
    pub fn tick_q8_at(&self, now_us: u64) -> u32;         // fractional tick × 256 (saturating at 0)
    pub fn shift(&self, ticks: u32);                       // D5, Relaxed store
}

// clock.rs (client)
pub struct ClockSync { /* 16 samples (rtt_us, offset_ticks_q8), min-rtt filter */ }
impl ClockSync {
    pub fn on_pong(&mut self, pong: &Pong, now_us: u64);
    pub fn rtt_us(&self) -> u32;       // min of the window
    pub fn jitter_us(&self) -> u32;    // mean absolute deviation of rtt in the window
    pub fn server_tick_q8(&self, now_us: u64) -> Option<u32>;  // estimated server tick now
}
pub struct LeadController { /* target, ema of lead feedback, rate */ }
impl LeadController {
    pub fn on_feedback(&mut self, lead_100us: i16, rtt_us: u32, jitter_us: u32, dt_us: u32);
    pub fn rate(&self) -> f32;          // local tick rate multiplier, 0.97..=1.03
    pub fn snap_ticks(&mut self) -> i32;// non-zero once when |error| > 4 ticks: + run ticks now, − hold ticks
}
```

`quant.rs`, `delta.rs`, `interest.rs` (state sync, chunk C11):

```rust
#[derive(Clone, Copy, Default, PartialEq, Eq)]   // `gen` is a Rust keyword: the field is `generation`
pub struct QEntity { pub id: u16, pub generation: u8, pub kind: u8, pub x: u32, pub y: u32, pub vx: i16, pub vy: i16,
                     pub rot: u16, pub hp: u8, pub flags: u8 }   // 20 bytes
pub struct QuantConfig { pub world_min: [f32; 2], pub pos_scale: f32, pub pos_bits: u8, pub vel_scale: f32,
                         pub vel_bits: u8, pub rot_bits: u8, pub id_bits: u8 }
/// Players → ids 0..8 (kind Player, hp, flags = player_flags low 8 bits), live projectiles → ids 8..8+cap
/// (kind Projectile, gen = gen as u8, flags = owner slot, rot 0). Connected players and live projectiles only. Clears `out` (capacity reserved at room build), ascending id order, no alloc.
pub fn fill_qframe(world: &World, q: &QuantConfig, out: &mut Vec<QEntity>);
pub fn quantize_one(id: u16, gen: u8, kind: u8, pos: [f32; 2], vel: [f32; 2], rot: f32, hp: u8, flags: u8,
                    q: &QuantConfig) -> QEntity;                 // f32→int via `as` (saturating), no transcendental
#[derive(Clone, Copy, Default)]
pub struct EntityView { pub id: u16, pub gen: u8, pub kind: u8, pub x: f32, pub y: f32, pub vx: f32, pub vy: f32,
                        pub rot: f32, pub hp: u8, pub flags: u8 }
pub fn dequantize(e: &QEntity, q: &QuantConfig) -> EntityView;

pub struct DeltaWriter<'a> { /* BitWriter + count + budget_bits */ }
impl<'a> DeltaWriter<'a> {
    pub fn new(out: &'a mut [u8], header: &DeltaHeader, budget_bytes: u32) -> Self;
    /// Writes one record against `base` (None = full). Returns false (and writes nothing) if the budget is spent.
    pub fn entity(&mut self, cur: &QEntity, base: Option<&QEntity>) -> bool;
    pub fn remove(&mut self, id: u16) -> bool;
    pub fn finish(self) -> Result<usize, EncodeError>;           // patches count in the header
    pub fn cost_bits(cur: &QEntity, base: Option<&QEntity>) -> u32; // exact cost, used for selection
}
pub struct DeltaReader<'a>;  // next(&mut self, base_of: impl Fn(u16) -> Option<QEntity>) -> Result<Option<Record>, DecodeError>
pub enum Record { Upsert(QEntity), Remove(u16) }

pub struct Grid { /* cell_size, dims, cell_start: Vec<u32>, items: Vec<u16>; capacity fixed at new() */ }
// All Grid lengths are in quantized position units; it covers a bounded area (outside it: edge cells).
impl Grid {
    pub fn new(world_min: [f32; 2], world_size: [f32; 2], cell: f32, max_items: u32) -> Self;
    pub fn rebuild(&mut self, items: &[QEntity]);                 // counting sort, alloc-free
    pub fn query(&self, center: [u32; 2], radius_cells: u16, f: impl FnMut(u16));
}
/// Partial selection of the highest priorities (in-place select_nth_unstable on a caller scratch slice).
pub fn select_top(scratch: &mut [(f32, u16)], k: usize) -> &[(f32, u16)];
```

Client (`client/`, chunk C2): see §5.10.

**Concurrency:** none inside the crate. `TickTimeline` is the only shared type (atomics, Relaxed; readers tolerate a
stale epoch for one tick).

**Allocation:** all encode/decode paths write into caller buffers; zero alloc. `StateAssembler` and `Predictor`
allocate at construction / `begin` only (capacity from `Welcome.state_len`, ring size from `max_predict`).

**Perf:** `encode_tick_block` ≤ 0.5 µs; `write_relay` (1 block) ≤ 0.3 µs; `decode_input` ≤ 0.2 µs; relay frame
decode (1–3 blocks) ≤ 1 µs; `DeltaWriter` ≤ 50 ns per record; `Grid::rebuild` (1 000 entities) ≤ 10 µs.

### 5.2 `rb_game_ticket` (`crates/game/ticket`)

No async, no JSON, no clock (time passed in). Deps: `ed25519-dalek`, `postcard`, `serde`, `thiserror`.

| File | Contents |
|---|---|
| `src/lib.rs` | re-exports |
| `src/claims.rs` | `JoinClaims`, `TicketBody` (borrowed `server_id`) |
| `src/sign.rs` | `TicketSigner` (feature `sign`, used by the API and loadbot) |
| `src/verify.rs` | `TicketVerifier` (key set by kid) |
| `src/directory.rs` | `MatchSpecDto`, `ServerStatusDto`, `RosterSlotDto` (serde derives, D9) |
| `examples/keygen.rs` | prints a fresh seed and public key (base64) for `.env` |

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinClaims { pub match_id: [u8; 16], pub user_id: [u8; 16], pub slot: u8, pub exp_unix_ms: u64 }
pub struct TicketSigner { kid: u8, key: ed25519_dalek::SigningKey }
impl TicketSigner {
    pub fn from_seed(kid: u8, seed: &[u8; 32]) -> Self;
    pub fn sign(&self, c: &JoinClaims, server_id: &str, nonce: u64) -> Vec<u8>;   // ≤ 256 bytes
    pub fn public_key(&self) -> [u8; 32];
}
pub struct TicketVerifier { server_id: String, keys: [(u8, Option<VerifyingKey>); 8] }
impl TicketVerifier {
    pub fn new(server_id: &str, keys: &[(u8, [u8; 32])]) -> Result<Self, TicketError>;
    pub fn verify(&self, ticket: &[u8], now_unix_ms: u64) -> Result<JoinClaims, TicketError>;
}
#[derive(Debug, thiserror::Error)]
pub enum TicketError { Malformed, UnknownKid, BadSignature, Expired, WrongServer, BadKey }
```

Verify order: length/version → kid → signature (`verify_strict`) → decode body → `server_id` equality → expiry
(`now ≥ exp` → `Expired`). Perf: verify ≤ 60 µs (one Ed25519 verify), runs on the io runtime, once per connection.

### 5.3 `rb_game_room` (`crates/game/room`)

Synchronous, clockless (`now_us` passed in), no threads, no tokio. Deps: sim crates, `bytes`, `rtrb`, `postcard`,
`thiserror`. `clippy.toml` already bans `Instant::now`, `thread::spawn`, `thread::sleep`.

| File | Contents |
|---|---|
| `src/lib.rs` | re-exports |
| `src/config.rs` | `RoomConfig`, `ModeSpec` |
| `src/room.rs` | `Room` (lifecycle, `step`, `publish`) |
| `src/player.rs` | `Player` slot state, `SessionParts` |
| `src/outbox.rs` | `trait Outbox`, `OutboxError` |
| `src/jitter.rs` | `InputBuffer` (tick-tagged ring of 64), `LeadWindow` |
| `src/applied.rs` | `AppliedRing` (64 × `TickInputs` + `EncodedBlock`), the in-memory part of the tick log (M7 flushes it) |
| `src/arena.rs` | `FrameArena` (one `BytesMut`, split per frame) |
| `src/relay_mode.rs` | relay publish |
| `src/sync_mode.rs` | state-sync publish (C12): `SyncClient`, interest, priority |
| `src/effect.rs` | `RoomEffect`, `MatchResult` |

```rust
pub use rb_sim_netcode::{MatchId, SessionId};   // defined in netcode (ids.rs) so rb_game_net can use them

pub struct ModeSpec { pub id: u16, pub name: &'static str, pub net: NetMode,
                      pub world: WorldConfig,          // deco_count 0, bot_mask 0, connected_mask 0 (D11); seed and bots per match
                      pub slots: u8,                   // ≤ MAX_PLAYERS (8)
                      pub match_ticks: u32,            // match length; end rule in §5.3.1 step 6
                      pub byte_budget: u32, pub view_radius_cells: u16 }   // QuantConfig lives in the codec (C11)
pub struct RoomConfig {
    pub match_id: MatchId, pub mode: &'static ModeSpec, pub seed: u64,
    pub roster: [Option<[u8; 16]>; 8],     // user id per slot; None = open (dev directory)
    pub input_redundancy: u8,              // 2 (D4)
    pub hash_every: u16,                   // 30
    pub max_predict: u8,                   // 48 (sent in Welcome): the largest client prediction window
    pub neutral_after_ticks: u32,          // missing input this long → InputFrame::default() (30)
    pub reconnect_grace_ticks: u32,        // disconnected this long → SysCmd::Leave (30 s)
    pub empty_close_ticks: u32,            // no connected player this long → close (30 s)
    pub kick_after_drop_ticks: u32,        // continuous outbox drops → Kick{SlowConsumer} (2 s)
    pub arena_bytes: u32,                  // FrameArena capacity (64 KiB relay, 256 KiB sync)
    pub keep_states: u8,                   // agent-debug: states kept at hash ticks for a desync dump (0; 8 in a feature build; relay only)
}

pub trait Outbox: Send {
    fn try_send(&mut self, frame: Bytes) -> Result<(), OutboxError>;
}
pub enum OutboxError { Full, Closed }

pub struct JoinRequest { pub slot: u8, pub session: SessionId, pub user_id: [u8; 16],
                         pub input: rtrb::Consumer<Inbound>, pub outbox: Box<dyn Outbox> }
pub struct SessionParts { pub session: SessionId, pub input: rtrb::Consumer<Inbound>, pub outbox: Box<dyn Outbox> } // moved out for D1

pub struct Room { /* world, players: [Player; 8], applied, hashes, arena, state_buf, pending, … */ }
impl Room {
    /// Builds everything (World::new, rings, arena, state_buf reserved to state_size_max). Side runtime only (D1).
    pub fn new(cfg: RoomConfig, timeline: Arc<TickTimeline>) -> Result<Room, WorldError>;
    pub fn match_id(&self) -> MatchId;
    pub fn tick(&self) -> u32;
    pub fn next_deadline_us(&self) -> u64;
    pub fn timeline(&self) -> &Arc<TickTimeline>;
    /// Slot gets the session; an existing session is retired (Kick{Replaced}) into `retired()`. Queues SysCmd::Join
    /// for the next tick if the slot was not in the world. Alloc-free.
    pub fn join(&mut self, req: JoinRequest) -> Result<(), (RoomJoinError, JoinRequest)>;   // BadSlot, NotInRoster, Closed; the request comes back
    pub fn leave(&mut self, slot: u8, session: SessionId);                    // ignores a stale session id
    /// Drain inputs, build TickInputs, apply + tick, record applied, hash, match-end rule. Alloc-free.
    pub fn step(&mut self, now_us: u64) -> StepReport;
    /// Encode + try_send to every connected client. Alloc-free in steady state (§7).
    pub fn publish(&mut self) -> PublishReport;
    pub fn status(&self) -> RoomStatus;                 // Running | Ending { until_tick } | Closed
    /// Effects the shard must forward; the room keeps an item until `effect_sent()` (MatchEnded never dropped).
    pub fn peek_effect(&mut self) -> Option<&RoomEffect>;
    pub fn effect_sent(&mut self);
    pub fn retired(&mut self) -> Option<SessionParts>;  // one per call; shard forwards as Effect::DropSession
}
pub struct StepReport { pub tick: u32, pub inputs_late: u16, pub inputs_missing: u16, pub inputs_early: u16, pub overflow: u16 }
pub struct PublishReport { pub frames: u16, pub bytes: u32, pub drops: u16, pub kicks: u8, pub arena_grew: bool }
pub enum RoomEffect { Started, PlayerConnected(u8), PlayerDisconnected(u8), MatchEnded(MatchResult),
                      Desync { slot: u8, tick: u32 } }
#[derive(Clone, Copy)]
pub struct MatchResult { pub match_id: MatchId, pub mode: u16, pub end_tick: u32, pub aborted: bool,
                         pub winner: Option<u8>, pub scores: [u32; 8], pub roster: [Option<[u8; 16]>; 8] }
```

#### 5.3.1 `step(now_us)` (relay mode)

1. For each slot with an input consumer: pop everything (`while let Ok(m) = input.pop()`), bounded at 64 per tick:
   - `Inbound::Input(p)`: lead sample `deadline_us(p.newest_tick) − p.recv_us` into `LeadWindow` (32 samples);
     for each frame tick `ft`: `ft ≤ last_applied_tick` → `late += 1`; `ft > t + 64` → `early += 1`, ignore;
     else `InputBuffer::put(ft, frame)` (later duplicates ignored). `ack_tick` stored.
   - `Inbound::Resync(r)`: `needs_state = true`; Desync → `RoomEffect::Desync` (rate-limited to 1 per slot per 10 s); with `keep_states` > 0 (an `agent-debug`
     build) the room also fills its one desync dump with its state of `r.tick` (`docs/debug.md`).
   - `Inbound::Leave`: disconnect the slot now.
   - `input.is_abandoned()` (reader ended): disconnect the slot.
2. `t = world.tick_count() + 1`. Build `TickInputs` on the stack: queued system commands (≤ 3, rest wait), then for
   each active slot `buffer.take(t)` or the last applied input (or `default()` after `neutral_after_ticks` missing).
3. `to_commands` (`SysCmd` → `Command::join(slot, false)` / `Command::leave(slot)`, inputs →
   `InputFrame::to_command`) → `world.apply(&cmds[..n]); world.tick();`
4. `applied.push(t, inputs)` and `encode_tick_block(&inputs, &applied.prev)` stored with it.
5. `t % hash_every == 0` → `hashes.push(t, world.state_hash())`; with `keep_states` > 0 also `world.save_into` into
   the kept buffer of that tick.
6. `t == mode.match_ticks` → scores = `world.players().kills` per slot, winner = the highest score (a tie means
   no winner) → `RoomEffect::MatchEnded` pending, status `Ending { until_tick: t + 2 s }` (`MatchEvent::Ended` to
   everyone, outboxes dropped at `until_tick`, then `Closed`). A player's `Ended` goes right after its frame of
   the end tick and before the Ending ticks' frames, and is retried each tick while the outbox is full: sent after
   them, a writer that frees one slot per tick never let it through. The rule is room-side: no sim API (§2).
7. Disconnected slots: past `reconnect_grace_ticks` → queue `SysCmd::Leave`. No connected player for
   `empty_close_ticks` → `MatchEnded{aborted: true}`, `Closed`.
8. If any player `needs_state`: `world.save_into(&mut state_buf)` once (capacity reserved at `new`), `state_tick = t`.

#### 5.3.2 `publish()` (relay mode)

For each connected player (with outbox):
- `needs_state`: send `Welcome` (first time) or nothing (resync), then up to 4 `StateChunk`s per tick until done;
  then `sent_upto = state_tick`, `needs_state = false`.
- else range `sent_upto+1 ..= t`. If the range is longer than `MAX_FRAME_TICKS`, set `needs_state` (resync).
- Frame: `RelayHeader { newest_tick: t, count, ack_input_tick: buffer.newest, lead_100us: lead.min()/100,
  overflow, hash: newest hash tick in range }` + copied blocks, written into the arena, `split().freeze()` → `Bytes`.
- `try_send`: `Ok` → `sent_upto = t`, `drop_since = None`; `Full` → `drop_since.get_or_insert(t)`, past
  `kick_after_drop_ticks` → `Kick{SlowConsumer}` (best effort) and disconnect; `Closed` → disconnect. On a socket that
  stops reading, the writer's `write_timeout` (also 2 s) usually ends the session first, so the room sees `Closed`
  and no `SlowConsumer` kick is sent.
- Disconnect = take `SessionParts` into `retired`, slot `Disconnected { since: t }`, `PlayerDisconnected` effect,
  `MatchEvent::PlayerDisconnected` to the others.

#### 5.3.3 `FrameArena`

One `BytesMut` of `arena_bytes`. Each frame: write at the tail, `split_to(len).freeze()`. Before a tick's publish, if
`capacity − len < worst case for this tick`, call `reserve(arena_bytes)`: when every previously sent `Bytes` has been
dropped by the writers, `bytes` reclaims the original allocation (no alloc). If a slow writer still holds frames, it
allocates a new buffer: counted as `arena_grew` (metric), the only allowed alloc in publish. T3 asserts steady state is
alloc-free; if `bytes` reclaim does not hold, switch to a fixed pool of N arenas rotated per tick (fix this spec).

#### 5.3.4 Join flow inside the room

`join(req)` (called by the shard on `ShardCtl::Join`): validate slot against the roster (`None` entries accept anyone in
dev), store consumer/outbox, `needs_state = true`, `welcome_pending = true`; queue `SysCmd::Join { slot, bot: false }`
if the slot is not in the world. The Welcome is written in `publish` of the tick after the join tick, so `state_tick`
includes the join. In an open room (`ModeSpec::open`) a human may take a bot slot over: the room queues the bot's
`Leave` and the human's `Join`, and turns the slot back into a bot when the human leaves or times out
(`docs/specs/open-room.md`).

**Session resume (M6).** `Hello.resume_tick = Some(r)` (the client kept its world at confirmed tick `r`) is passed in
`JoinRequest.resume_tick`. When the slot is still in the world, `r ≤ t`, `t − r < APPLIED − 8` and every block
`r+1..=t` is in the applied ring, the join skips the full state: `Welcome { state_tick: r, state_len: 0 }`, then the
relay from `r + 1` (up to 4 frames of `MAX_FRAME_TICKS` per tick). Otherwise the normal Welcome + state. A relay range
that leaves the ring still falls back to a full state; the client accepts a `StateChunk` at offset 0 while Running
and loads it like a resync.

#### 5.3.5 State-sync mode (chunk C12)

The encoder logic is world-agnostic and lives in `rb_sim_netcode::sync` (`SyncEncoder`, `SyncClientState`), so B3
can bench it with a synthetic 100-avatar crowd. The room's `sync_mode.rs` only feeds it. Per tick after `step`:
`fill_qframe(&world, quant, &mut qframe)` once (capacity 8 + projectile_cap), then `SyncEncoder::prepare(&qframe)`
(grid rebuild + id index). Per client, `SyncClientState { last_sent: Vec<QEntity> (by id), sent, prio: Vec<f32>,
out_for, pending }` is sized at construction; the view stamps and the selection scratch are shared in `SyncEncoder`.
The grid covers ±64 units with 4-unit cells; hysteresis is `tick_hz / 2` ticks. Each client then goes through these steps:
1. Candidates = grid query around the client's avatar (`view_radius_cells`) + the own entity.
2. For each candidate whose `qframe[id] != last_sent[id]`: `prio[id] += weight(kind) / (1 + dist_cells)`.
3. Write order: the own entity (always first, so no burst of removals can crowd it out), then removal records
   (entities in `sent_mask` that are destroyed or out of view past the hysteresis), then
4. the others by `select_top` priority, until the budget is spent (a record that does not fit is skipped).
5. On `try_send` `Ok`: commit `last_sent[id]`, `sent_mask`, `prio[id] = 0` for the written ids (kept in scratch).
   `Full`: commit nothing (D2), priorities keep growing.

Inputs in state sync are not relayed; the room applies them the same way (jitter buffer, repeat-last).

**Join and resync:** no `StateChunk`s. The room sends `Welcome` (`state_len = 0`, roster = own entry) and then deltas;
the first ones carry full records. A `ResyncRequest` (or a replaced session) resets the client's baselines and sends
`Welcome` again, which tells the client to drop its replica. The room saves no full state in this mode and ignores
`Hello.resume_tick` (no session resume).

**Shared `Bytes` (main spec §16.2):** `MatchEvent`s and `StateChunk`s are encoded once per publish and the same
`Bytes` goes to every receiver. A `StateDelta` header carries per-client fields (`ack_input_tick`, lead, `own_id`),
so two clients' frames are never equal and each is encoded into the arena. Sharing delta bodies would need those
fields in a message of their own (a wire change).

**Concurrency:** single-threaded (owned by one shard). Shares only `Arc<TickTimeline>` (atomics) and the SPSC/mpsc
endpoints (lock-free).

**Allocation:** none in `join`, `leave`, `step`, `publish` after `new` (counting-allocator test, T3). `World::save_into`
writes into reserved capacity. Postcard encodes with `to_slice` into the arena.

**Perf (8p @ 60 Hz, §16.6):** `step` p50 ≤ 0.2 ms, p99 ≤ 0.4 ms (sim dominates); `publish` ≤ 40 µs for 8 clients
(≤ 5 µs per client: header + memcpy + `try_send`); memory ≤ 256 KiB per room besides the world. State sync encoder
(100p @ 20 Hz, synthetic crowd in B3): ≤ 5 ms for 100 clients (≤ 50 µs per client), ≤ 4 MiB of per-client state.
arena8-sync (8p @ 30 Hz): `publish` ≤ 0.1 ms.

### 5.4 `rb_game_shard` (`crates/game/shard`)

Owns the thread. Deps: sim, room, `crossbeam-channel`, `hdrhistogram`. No tokio (checked transitively).

| File | Contents |
|---|---|
| `src/lib.rs` | `spawn_shard`, `ShardHandle`, `ShardConfig` |
| `src/ctl.rs` | `ShardCtl` |
| `src/effect.rs` | `Effect` |
| `src/clock.rs` | `TickClock`, `sleep_until` |
| `src/run.rs` | the loop |
| `src/metrics.rs` | `ShardMetrics`, `Counters`, `MetricsPipe` |

```rust
pub struct ShardConfig {
    pub index: u16, pub max_rooms: u16 /*40*/, pub spin_us: u32 /*DEFAULT_SPIN_US: 250, macOS 6000*/, pub max_catch_up: u8 /*3*/,
    pub ctl_batch: u16 /*64*/, pub metrics_period_ms: u32 /*1000*/,
    pub on_thread_start: Option<Box<dyn FnOnce(u16) + Send>>,   // pin / timerslack / fifo, from bins/game
}
pub enum ShardCtl {
    Adopt(Box<Room>),
    Join { match_id: MatchId, req: JoinRequest },
    Leave { match_id: MatchId, slot: u8, session: SessionId },
    Drain,       // stop accepting Adopt; rooms run to the end
    Shutdown,    // rooms get MatchEnded{aborted}, then the thread exits
}
pub enum Effect {
    RoomStarted { shard: u16, match_id: MatchId },
    Room { shard: u16, match_id: MatchId, effect: RoomEffect },
    RoomClosed { shard: u16, room: Box<Room> },
    RoomFailed { shard: u16, match_id: MatchId, tick: u32, room: Box<Room>, panic: Box<dyn Any + Send> },
    DropSession(SessionParts),
    JoinFailed { match_id: MatchId, session: SessionId, why: RoomJoinError, req: JoinRequest },
    Stopped { shard: u16 },   // the shard thread left its loop (after Drain or Shutdown)
    Desync(Box<DesyncState>), // agent-debug: a room's state at a desync tick (`docs/debug.md`)
}
pub struct TickClock { epoch: Instant }
impl TickClock { pub fn new(epoch: Instant) -> Self; pub fn now_us(&self) -> u64; }
pub struct MetricsPipe { pub full_tx: Sender<Box<ShardMetrics>>, pub empty_rx: Receiver<Box<ShardMetrics>> }
pub struct ShardMetrics { pub shard: u16, pub step_us: Histogram<u32>, pub publish_us: Histogram<u32>,
                          pub lateness_us: Histogram<u32>, pub busy_ratio_pct: Histogram<u32>, pub c: Counters }
pub struct Counters { pub ticks: u64, pub ticks_dropped: u64, pub frames: u64, pub bytes_out: u64,
                      pub outbox_drops: u64, pub input_late: u64, pub input_missing: u64, pub input_overflow: u64,
                      pub panics: u64, pub kicks: u64, pub arena_grew: u64, pub rooms: u32, pub players: u32 }
pub struct ShardHandle { pub index: u16, pub ctl: Sender<ShardCtl>, pub rooms: Arc<AtomicU32>, pub thread: JoinHandle<()> }
pub fn spawn_shard(cfg: ShardConfig, clock: TickClock, effects: Sender<Effect>, metrics: MetricsPipe)
    -> std::io::Result<ShardHandle>;
```

Loop (`run.rs`):

```
on_thread_start(index)
rooms: Vec<RoomSlot> with capacity max_rooms (RoomSlot { room: Box<Room>, panicked: bool })
retry: fixed array [Option<Effect>; 64]
loop {
  for _ in 0..ctl_batch: match ctl.try_recv() { Adopt → push (≤ max_rooms, else Effect::RoomClosed back) ;
        Join → room.join(req) or Effect::JoinFailed ; Leave → room.leave ; Drain ; Shutdown → exit path }
  flush retry array (try_send)
  now = clock.now_us()
  for slot in rooms where room.next_deadline_us() ≤ now:
      for n in 0..max_catch_up while room.next_deadline_us() ≤ now:
          lateness.record(now − deadline)
          a = now_us(); r = catch_unwind(AssertUnwindSafe(|| room.step(now)));  b = now_us()
          r ok → r2 = catch_unwind(AssertUnwindSafe(|| room.publish()));          c = now_us()
          panic → Effect::RoomFailed (room moved out with swap_remove), panics += 1, continue outer
          step_us.record(b − a); publish_us.record(c − b); counters += reports
      if still behind: skipped = (now − deadline)/period; room.timeline().shift(skipped); ticks_dropped += skipped
      forward room effects (peek_effect → try_send → effect_sent), retired sessions (DropSession)
      status Closed → Effect::RoomClosed (swap_remove), rooms.fetch_sub(1)
  every metrics_period: try swap (full_tx.try_send(current), empty_rx.try_recv() → current)
  next = min(next_deadline_us) over rooms (linear scan, N ≤ 64)
  sleep_until(next) with recv_timeout(next − now − spin_us) / spin; a ctl message wakes the loop early
}
```

`catch_unwind` requires `panic = "unwind"` (`game-release`). The panic hook (`bins/game`) logs and reports to Sentry;
it must not abort. `Room` must be dropped on the side runtime even after a panic (moved in `RoomFailed`).

**Concurrency:** the shard shares nothing with tokio except lock-free queue endpoints and atomics (`rooms` counter,
`TickTimeline`). Never `.await`, never `send` (blocking): only `try_send`/`try_recv`/`recv_timeout`.

**Allocation:** none after start (D1). Histograms created with fixed bounds (1 µs .. 1 s, 3 significant figures)
before the loop; `record` saturates instead of resizing (`auto(false)`).

**Perf:** loop overhead ≤ 5 µs per room per tick; lateness p99 ≤ 100 µs, p99.9 ≤ 500 µs at rated load; rated load =
`max_rooms` 40 (8p@60Hz) with busy ≤ 75 %.

### 5.5 `rb_game_net` (`crates/game/net`)

Tokio, no threads, no JSON, no HTTP crates. Deps: sim (netcode), `tokio`, `tokio-tungstenite`, `futures-util`,
`bytes`, `rtrb`, `tracing`, `thiserror`.

| File | Contents |
|---|---|
| `src/lib.rs` | re-exports |
| `src/transport.rs` | `Connection`, `ConnTx`, `ConnRx`, `Listener`, `NetError` |
| `src/ws.rs` | `WsListener`, `WsConfig`, `WsConn` (tokio-tungstenite driver) |
| `src/session.rs` | `run_session`, reader and writer tasks |
| `src/admission.rs` | `trait Admission`, `Admitted`, `CloseReason` |
| `src/limits.rs` | `SessionConfig`, `TokenBucket` |

```rust
pub trait Connection: Send + 'static {
    type Tx: ConnTx; type Rx: ConnRx;
    fn peer(&self) -> SocketAddr;
    fn split(self) -> (Self::Tx, Self::Rx);
}
pub trait ConnRx: Send + 'static {
    fn recv(&mut self) -> impl Future<Output = Result<Option<Bytes>, NetError>> + Send;   // None = closed
}
pub trait ConnTx: Send + 'static {
    fn feed(&mut self, frame: Bytes) -> impl Future<Output = Result<(), NetError>> + Send;
    fn flush(&mut self) -> impl Future<Output = Result<(), NetError>> + Send;
    fn close(self, code: u16, reason: &'static str) -> impl Future<Output = ()> + Send;
    fn datagram(&mut self) -> Option<&mut dyn DatagramTx> { None }     // WT later (M11)
}
pub trait DatagramTx: Send { fn try_send(&mut self, frame: Bytes) -> Result<(), NetError>; }
pub trait Listener: Send + 'static {
    type Conn: Connection;
    fn accept(&mut self) -> impl Future<Output = Result<Self::Conn, NetError>> + Send;   // handshake done
}

pub struct WsConfig { pub bind: SocketAddr, pub path: String /*"/play"*/, pub allowed_origins: Vec<String>,
                      pub handshake_timeout: Duration /*5 s*/, pub max_message: usize /*1024*/,
                      pub write_buffer: usize /*16 KiB*/, pub max_write_buffer: usize /*256 KiB*/ }

pub trait Admission: Send + Sync + 'static {
    /// Verifies the Hello, finds or creates the room, enqueues the join. Err → Reject is sent and the socket closed.
    fn admit(&self, hello: &[u8], peer: SocketAddr) -> impl Future<Output = Result<Admitted, Reject>> + Send;
    fn closed(&self, session: SessionId, why: CloseReason);
}
pub struct Admitted { pub session: SessionId, pub input: rtrb::Producer<Inbound>,
                      pub outbox: tokio::sync::mpsc::Receiver<Bytes>, pub timeline: Arc<TickTimeline> }
pub struct SessionConfig { pub hello_timeout: Duration /*5 s*/, pub write_timeout: Duration /*2 s*/,
                           pub idle_timeout: Duration /*10 s without any message*/,
                           pub input_rate: (u32, u32) /*refill 120/s, burst 30*/, pub ctrl_rate: (u32, u32) /*10/s, 10*/ }
pub async fn serve<L: Listener, A: Admission>(listener: L, adm: Arc<A>, cfg: SessionConfig, epoch: Instant,
                                              shutdown: CancellationToken /* or watch::Receiver<bool> */);
```

`SessionId`/`MatchId` come from `rb_sim_netcode::ids` (net may not depend on room).

Session (`session.rs`):
- **reader**: `recv` Hello within `hello_timeout` (tag check, size ≤ 1024) → `adm.admit(..)`. On `Ok`, spawn the
  writer, then loop: `recv` → per-tag size check → rate limit → `Input` → `decode_input(msg, now_us)` →
  `producer.push(Inbound::Input(p))` (full → drop, D3); `Ping` → encode `Pong { client_us, timeline.tick_q8_at(now) }`
  → `ctrl_tx.try_send`; `ResyncRequest` → push `Inbound::Resync`; `Leave` → push `Inbound::Leave`, end. Unknown tag,
  bad decode, text frame → `Kick{Protocol}` via ctrl and close. Exit drops the producer (the room sees
  `is_abandoned`), then `adm.closed(session, why)`.
- **writer**: `loop { biased select: ctrl_rx.recv(), outbox.recv() }` → `feed`, then drain up to 8 more with
  `try_recv` → `feed`, then `flush` under `write_timeout`. `outbox` returns `None` (room dropped the sender) → drain ctrl,
  `close(1000)`. Timeout or error → close and stop; the reader ends on the closed socket.
- `tcp.set_nodelay(true)`. WS-level ping/pong is answered by tungstenite; app-level `Ping` is separate.

**Concurrency:** two tasks per connection on the io runtime; they share only the WS halves (split by
`futures_util::StreamExt::split`) and two mpsc channels. No locks shared with shards.

**Allocation:** allowed (io runtime): tungstenite allocates per received message; `Pong` and `Reject` allocate `Bytes`.
The input path allocates nothing beyond tungstenite's message buffer (`InputPacket` is Copy into the ring).

**Perf:** per message ≤ 5 µs of io CPU (recv decode + push, or feed + write) → one io thread ≈ 200k msgs/s; 8p@60Hz is
960 msgs/s per room (480 in + 480 out), so 2 io threads cover ≈ 200+ rooms. Measured by L1.

### 5.6 `rb_game_host` (`crates/game/host`)

Tokio, no threads (`spawn_blocking` is allowed), no JSON, no HTTP crates. Declares the ports (§16.3).
Deps: sim, room, shard, net, ticket, `tokio`, `async-trait`, `bytes`, `rtrb`, `crossbeam-channel`, `tracing`,
`thiserror`.

| File | Contents |
|---|---|
| `src/lib.rs` | `run`, `HostConfig`, `Runtimes` (no `HostHandle`: `run` takes a shutdown `watch::Receiver`) |
| `src/ports.rs` | `JoinVerifier`, `RoomDirectory`, `MatchResultSink`, `ReplayStore`, `Providers`, `PortError`, `MatchSpec`, `ServerStatus` |
| `src/admission.rs` | `HostAdmission` (impl `net::Admission`) |
| `src/router.rs` | `RoomRouter` (match → shard, one creation per match) |
| `src/builder.rs` | builds `Box<Room>` on the side runtime from `MatchSpec` + `ModeSpec` |
| `src/outbox.rs` | `TokioOutbox` (impl `room::Outbox` over `mpsc::Sender<Bytes>`) |
| `src/effects.rs` | pump (`spawn_blocking`) + dispatcher |
| `src/heartbeat.rs` | `ServerStatus` every 2 s |
| `src/metrics.rs` | per-shard aggregation, Prometheus text |
| `src/admin.rs` | minimal HTTP/1.1: `GET /metrics`, `/healthz`, `/readyz` (D7); with `HostConfig.debug` (an `agent-debug` build), `/debug/logs`, `/debug/rooms` and `/debug/desyncs` (`docs/debug.md`) |
| `src/drain.rs` | `Draining` flag, shutdown sequence |

```rust
pub struct MatchSpec { pub match_id: MatchId, pub mode: u16, pub seed: u64, pub server_id: String,
                       pub roster: Vec<(u8, [u8; 16])>, pub bots: u8 /*D11*/, pub created_unix_ms: u64 }
pub struct ServerStatus { pub server_id: String, pub region: String, pub public_url: String, pub proto: u16,
                          pub rooms: u32, pub capacity: u32, pub players: u32, pub draining: bool, pub unix_ms: u64 }

pub trait JoinVerifier: Send + Sync { fn verify(&self, ticket: &[u8], now_unix_ms: u64) -> Result<JoinClaims, RejectCode>; }
#[async_trait] pub trait RoomDirectory: Send + Sync {
    async fn match_spec(&self, id: &MatchId) -> Result<Option<MatchSpec>, PortError>;
    async fn heartbeat(&self, s: &ServerStatus, ttl: Duration) -> Result<(), PortError>;
}
#[async_trait] pub trait MatchResultSink: Send + Sync {   // at-least-once, idempotent by match_id
    async fn record(&self, r: &MatchResult) -> Result<(), PortError>;
}
#[async_trait] pub trait ReplayStore: Send + Sync {        // declared now, used in M7
    async fn append(&self, match_id: &MatchId, chunk: Bytes) -> Result<(), PortError>;
    async fn finish(&self, match_id: &MatchId) -> Result<(), PortError>;
}
pub struct Providers { pub verifier: Arc<dyn JoinVerifier>, pub directory: Arc<dyn RoomDirectory>,
                       pub results: Arc<dyn MatchResultSink>, pub replays: Arc<dyn ReplayStore>,
                       pub unix_ms: Arc<dyn Fn() -> u64 + Send + Sync> }
pub struct HostConfig { pub server_id: String, pub region: String, pub public_url: String,
                        pub ws: WsConfig, pub session: SessionConfig, pub admin_bind: SocketAddr,
                        pub shards: Vec<ShardConfig>, pub modes: &'static [ModeSpec], pub room_defaults: RoomDefaults,
                        pub drain_grace: Duration }
pub struct Runtimes { pub io: tokio::runtime::Handle, pub side: tokio::runtime::Handle }
pub async fn run(cfg: HostConfig, p: Providers, rt: Runtimes, shutdown: impl Future<Output = ()> + Send) -> Result<(), HostError>;
```

Admission (`HostAdmission::admit`, io runtime):
1. `decode_control::<Hello>`; `proto` / `fingerprint` mismatch → `Reject`.
2. `verifier.verify(ticket, unix_ms())` → claims (sync, ≤ 60 µs).
3. Draining and the match is not live here → `Reject{Draining}`.
4. `router.route(claims.match_id)`: `Live(shard, timeline)` or create once per match: a
   `Mutex<HashMap<MatchId, Arc<tokio::sync::OnceCell<Route>>>>` (lock held only to clone the `Arc`, never across
   `.await`); `get_or_try_init` → `directory.match_spec` (not found → `MatchNotFound`; `server_id` mismatch →
   `WrongServer`) → pick the shard with the fewest rooms (`rooms` atomics) → build `Box<Room>` on the side runtime
   (`side.spawn(..).await`) → `ctl.try_send(Adopt)` (full → `Busy`).
5. Create `rtrb::RingBuffer::<Inbound>::new(64)` and `mpsc::channel::<Bytes>(4)`; `ctl.try_send(Join { match_id,
   JoinRequest { slot, session, user_id, input: consumer, outbox: Box::new(TokioOutbox(tx)) } })` (full → `Busy`).
6. Return `Admitted { session, input: producer, outbox: rx, timeline }`. The room sends `Welcome` itself.

`closed()` → `ctl.try_send(Leave)` (best effort; the room also detects abandonment). Router entries are removed on
`RoomClosed`/`RoomFailed`. Ended matches stay as `Ended` tombstones for 60 s so late joins get `MatchEnded`.

Effects dispatcher (side runtime): `Room{MatchEnded}` → `results.record` with retry (100 ms → 5 s backoff, forever
while the process runs); `RoomClosed`/`RoomFailed` → drop the room (`RoomFailed` also records
`MatchResult{aborted:true}` and reports to Sentry with the panic message); `DropSession` → drop; `JoinFailed` → drop
the request (the session sees its outbox close and sends `Reject{SlotTaken|…}` first if possible). Metrics: receive
`Box<ShardMetrics>`, merge into the Prometheus snapshot (allocations fine here), `reset()`, return through `empty`.

Heartbeat (side, 2 s, TTL 6 s): `ServerStatus` from shard counters + `draining`. Drain: SIGTERM → `draining = true`
(heartbeat says so at once) → `Drain` to every shard → wait until rooms = 0 or `drain_grace` → `Shutdown` → join
threads. Full drain behavior and tests: M7.

Prometheus metrics (labels: `shard` only, never room): `game_tick_step_us` and `game_tick_publish_us` and
`game_tick_lateness_us` (summary p50/p90/p99/p999), `game_ticks_total`, `game_ticks_dropped_total`,
`game_outbox_drops_total`, `game_input_late_total`, `game_input_missing_total`, `game_input_overflow_total`,
`game_room_panics_total`, `game_kicks_total`, `game_arena_grew_total`, `game_rooms`, `game_players`,
`game_sessions` (host), `game_rejects_total{code}`, `game_bytes_out_total`.

**Concurrency:** router map lock only on the io runtime, never held across `.await`, never touched by a shard. All
calls into shards are `try_send`.

**Allocation:** allowed (io/side runtimes). Room construction and every drop of room memory happen here (D1).

**Perf:** admission ≤ 200 µs without a directory lookup; first join of a match ≤ 5 ms (one Redis GET + room build).

### 5.7 `rb_game_app` (`crates/game/app`)

The game's composition root: config, adapters, mode table, observability. May use `serde_json`, figment and the safe
infra crates (§16.4); never `rb_kernel_config`/`rb_kernel_platform`.

| File | Contents |
|---|---|
| `src/lib.rs` | `pub async fn build(cfg: &GameConfig) -> Result<(HostConfig, Providers), AppError>` |
| `src/config.rs` | `GameConfig`, read from `GAME_*` env by hand (no figment), incl. `GAME_REDIS_KEY_PREFIX` |
| `src/modes.rs` | `MODES: &[ModeSpec]`: `arena8` (id 1: relay, 60 Hz, 8 slots, 5 min), `duel` (id 2: relay, 60 Hz, 2 slots, 3 min), `arena8-sync` (id 3: state sync, 30 Hz, 8 slots, quant + budget 600 B), `open` (id 4: relay, 60 Hz, 8 slots, 30 min,
`open: true`, `docs/specs/open-room.md`). All use `deco_count 0`, `bot_mask 0`, `connected_mask 0`, `projectile_cap 256` (D11); a match's bots come from `MatchSpec::bots` through `RoomConfig::with_bots` |
| `src/adapters/verifier.rs` | `TicketJoinVerifier` (wraps `TicketVerifier`, maps errors to `RejectCode`) |
| `src/adapters/redis_directory.rs` | `CacheDirectory` over `Arc<dyn rb_infra_cache::Cache>` (JSON DTOs from `rb_game_ticket::directory`) |
| `src/adapters/dev_directory.rs` | `DevDirectory`: any match id → `MatchSpec { mode: GAME_DEV_MODE, seed: hash(match_id), roster: open }`, heartbeat no-op (refused unless `GAME_ENV != production`) |
| `src/adapters/result_log.rs` | `LogResultSink` (M5/M6); `QueueResultSink` over `rb_infra_queue` Redis driver is M7 |
| `src/adapters/replay_noop.rs` | `NoopReplayStore` (M7 replaces) |
| `src/observe.rs` | tracing subscriber + Sentry via `rb_infra_observability` |

Config keys (`GAME_*`): `SERVER_ID` (required), `REGION` (`local`), `PUBLIC_URL` (`ws://localhost:7000/play`),
`BIND` (`0.0.0.0:7000`), `ADMIN_BIND` (`127.0.0.1:7001`), `IO_THREADS` (2), `SIDE_THREADS` (1), `SHARDS` (0 = auto:
cores − io − side − 1, ≥ 1), `MAX_ROOMS_PER_SHARD` (40), `SPIN_US` (250; 6000 on macOS), `PIN_CORES` (false), `SCHED_FIFO` (false),
`TICKET_KEYS` (`kid:base64pub,…`, required), `DIRECTORY` (`redis` | `dev`), `REDIS_URL`, `DEV_MODE` (1),
`ALLOWED_ORIGINS`, `DRAIN_GRACE_S` (900), `ENV` (`development`), plus `SENTRY_DSN`, `RUST_LOG`.
Production validation: `DIRECTORY=redis`, `TICKET_KEYS` without the loadbot kid range (250–255) unless
`GAME_ALLOW_LOADBOT_KEYS=true`.

### 5.8 `bins/game` (`crates/bins/game`, `rb_bin_game`)

| File | Contents |
|---|---|
| `src/main.rs` | load config → observability → build runtimes → `rb_game_app::build` → `rb_game_host::run(.., shutdown = SIGTERM/SIGINT)` → exit code |
| `src/alloc.rs` | `#[global_allocator] static GLOBAL: tikv_jemallocator::Jemalloc` behind feature `jemalloc` (default, `cfg(not(target_env = "msvc"))`); feature `mimalloc` for the comparison bench |
| `src/os.rs` | `thread_start_hook(cfg) -> Box<dyn FnOnce(u16) + Send>`: `core_affinity::set_for_current` (if `PIN_CORES`), `nix::sys::prctl::set_timerslack(1)` (Linux), `thread_priority` FIFO (if `SCHED_FIFO`) |
| `src/panic.rs` | panic hook: log + Sentry, never abort |

Runtimes: `tokio::runtime::Builder::new_multi_thread().worker_threads(io).thread_name("game-io").enable_all()` and
the same for `game-side`. On macOS each `game-io` worker starts at the top thread priority (`on_thread_start`), like
the shard threads: at the default priority, CPU-bound processes beside the node starved the session writers and
filled the 4-frame outboxes (docs/performance.md). Main thread blocks on `io.block_on(run(..))` only for the shutdown future; `run` spawns its
tasks onto the given handles. Build: `cargo build -p rb_bin_game --profile game-release`. `apps/rust-api/docker/game.Dockerfile`
(cargo chef cook `-p rb_bin_game --profile game-release`, distroless/cc) ships in chunk C8 but is not built by any gate.

### 5.9 Matchmaking: `modules/matchmaking` (`rb_mod_matchmaking`), served by `bins/api`

A normal API module (the module layout), wired in `crates/app/src/modules/matchmaking.rs`. The only game edge is
`rb_game_ticket` (feature `sign`), allowed by `MODULE_GAME_EDGES`.

| File | Contents |
|---|---|
| `src/lib.rs` | `MatchmakingModule` (impl `Module`: routes, jobs) |
| `src/domain/mode.rs` | `Mode { name, id, size, min_players, fill_bots, open }`: `arena8` (8, 1, bots), `duel-dev` (game mode `duel`: 2, 2, no bots, non-production only), `arena8-sync` (8, 1, bots), `open` (8, drop-in: matched at once to a free slot of a shared room, no fill wait,
`docs/specs/open-room.md`). `fill_wait(bot_fill)`: `MATCHMAKING_FILL_WAIT_MS` when `fill_bots`, else 0. `bot_mask(n)`: the slots `n..size` when `fill_bots` (D11) |
| `src/domain/request.rs` | `RequestStatus { Queued, Matched, Cancelled, Expired }`, transitions |
| `src/domain/errors.rs` | `MatchmakingError` (→ kernel error codes) |
| `src/app/ports.rs` | `RequestStore`, `ServerPicker`, `MatchSpecWriter`, `TicketMinter` |
| `src/app/enqueue.rs` | create request (one queued request per user → 409), then `form_matches` inline (best effort) |
| `src/app/poll.rs` | status; when matched, mint a fresh ticket (30 s). With `waitMs`, long poll: hold a `queued` request (≤ 5 s), run `form_matches` when its fill wait ends, wake on match or cancel (in-process), recheck every 500 ms |
| `src/app/cancel.rs`, `src/app/rejoin.rs` | cancel queued; new ticket for a roster member of a live match |
| `src/app/form_matches.rs` | the matcher (also the cron job body) |
| `src/infra/store.rs` | sqlx: `matchmaking_requests`, `matchmaking_matches` |
| `src/infra/directory.rs` | `CacheServerPicker` (reads `game:srv:<id>` for each configured id, 1 s in-process cache), `CacheMatchSpecWriter` (`game:match:<id>`, TTL 15 min) |
| `src/infra/ticket.rs` | `Ed25519TicketMinter` (`rb_game_ticket::TicketSigner`, base64url) |
| `src/http/*.rs` | handlers + `schemas.rs` (utoipa) |
| `migrations/<ts>_matchmaking.sql` | tables below |

HTTP (member auth, JSON in camelCase like the rest of the API; snake_case below is the field meaning):

| Method, path | Body → response |
|---|---|
| `POST /v1/matchmaking/requests` | `{ mode, region? }` → `202 { request_id, status: "queued" }`; 409 if one is queued. Mode `open`: `202 { request_id, status: "matched", match }` at once, 503 `TEMPORARILY_UNAVAILABLE` when no room can be had |
| `GET /v1/matchmaking/requests/{id}?waitMs=` | → `{ status, match?: { match_id, server_url, slot, ticket, ticket_expires_at } }`; `waitMs` (default 0, capped at 5000) holds the answer while `queued` |
| `DELETE /v1/matchmaking/requests/{id}` | → 204 (queued only) |
| `POST /v1/matchmaking/matches/{match_id}/ticket` | → `{ match_id, server_url, slot, ticket, ticket_expires_at }` (rejoin; roster member, match not ended) |

Schema (names per `tools/check_schema_names`):

```sql
CREATE TABLE matchmaking_matches (
  id uuid PRIMARY KEY, mode text NOT NULL, region text NOT NULL, server_id text NOT NULL, server_url text NOT NULL,
  seed bigint NOT NULL,
  status text NOT NULL CHECK (status IN ('live','ended','aborted')),
  created_at timestamptz NOT NULL DEFAULT now(), ended_at timestamptz, result jsonb);
CREATE TABLE matchmaking_requests (
  id uuid PRIMARY KEY, user_id uuid NOT NULL,   -- no cross-module FK; users registry: Keep
  mode text NOT NULL, region text NOT NULL,
  status text NOT NULL CHECK (status IN ('queued','matched','cancelled','expired')),
  match_id uuid REFERENCES matchmaking_matches(id), slot smallint,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE UNIQUE INDEX matchmaking_requests_one_queued ON matchmaking_requests (user_id) WHERE status = 'queued';
CREATE INDEX matchmaking_requests_queue ON matchmaking_requests (mode, region, created_at) WHERE status = 'queued';
CREATE INDEX matchmaking_requests_match ON matchmaking_requests (match_id) WHERE match_id IS NOT NULL;
```
Migration file: `<ts>_matchmaking_queues.sql` (check-migrations needs `<module>_<what>`).

`form_matches(mode, region)` (one transaction): `SELECT … WHERE status='queued' AND mode=$1 AND region=$2 ORDER BY
created_at LIMIT size FOR UPDATE SKIP LOCKED`; form when `n == size` or (`n ≥ min_players` and the oldest waited
`≥ mode.fill_wait`; `created_at` is written from the application clock that measures the wait); pick a server (`ServerPicker`: same region, `proto` matches, not draining, lowest `rooms/capacity`; none
→ leave queued); seed = random `u64`; `bots = mode.bot_mask(n)` (D11: the slots `n..size` of a `fill_bots` mode, so
a lone `arena8` player plays with seven bots after the fill wait, and everyone who queued within it shares the room); write `game:match:<id>` **before** commit (an orphan spec just expires); insert
the match, set requests `matched` with slots `0..n`; commit. Cron job `matchmaking.form-matches` every 1 s (bins/worker)
runs it for every (mode, region) with queued rows and expires requests queued > 120 s. It is the backstop: a held status
request forms its queue on time, while a cron job also waits for the queue driver's 1 s poll. Never calls a game node (§16.5).

Config (`matchmaking` group in `rb_kernel_config`): `MATCHMAKING_GAME_SERVERS` (D8), `MATCHMAKING_TICKET_KEY`
(secret, base64 32-byte seed; required in production), `MATCHMAKING_TICKET_KID` (1), `MATCHMAKING_GAME_PROTO` (1),
`MATCHMAKING_FILL_WAIT_MS` (1000).
Dev: `.env.example` gets a dev-only key pair (marked) so `bins/api` and `bins/game` agree locally.

`MatchResultSink` → job `matchmaking.record-result` → `bins/worker` updates `matchmaking_matches` (idempotent by id):
M7. The job name and payload (`{ match_id, end_tick, aborted, winner_slot, scores }`) are fixed here so M7 only wires it.

### 5.10 Client netcode

Three layers: Rust logic in `rb_sim_netcode::client` (native-testable, used by loadbot verify bots), `bins/wasm`
`net_*` exports, and the TS `NetClient` in `@repo/engine` running **in the sim worker** next to the wasm. The engine's
worker loop, slot ring and snapshot writer belong to the client spec; this section only adds the net path (flag:
client spec must call `net_advance` from its tick loop when online and write snapshots from `net_world()`).

#### 5.10.1 `ClientSession` (`rb_sim_netcode::client`)

```rust
pub struct ClientConfig { pub world: fn(mode: u16) -> Option<WorldConfig>, pub max_predict_cap: u8 /*48*/,
                          pub input_delay: bool /*true: adaptive input delay, §5.10.2*/ }
pub enum ClientState { Idle, AwaitWelcome, Loading, Running, Resyncing, Closed(CloseCause) }
pub struct ClientSession { /* state, predictor, assembler, clock, lead, inputs, hashes, out queue, stats */ }
impl ClientSession {
    pub fn new(cfg: ClientConfig) -> Self;
    pub fn hello(&mut self, ticket: &[u8], fingerprint: u64, now_us: u64);    // queues Hello
    pub fn on_message(&mut self, msg: &[u8], now_us: u64) -> Result<(), DecodeError>;
    /// Runs as many predicted ticks as the local tick clock (rate from LeadController) says are due; samples the
    /// same `input` for each. Queues one Input message per tick and a Ping every 250 ms. Returns ticks stepped.
    pub fn advance(&mut self, now_us: u64, input: InputFrame) -> u32;
    pub fn world(&self) -> Option<&World>;          // predicted world (Running)
    pub fn confirmed_tick(&self) -> u32; pub fn predicted_tick(&self) -> u32;
    pub fn take_outgoing(&mut self, out: &mut [u8]) -> usize;   // [len u16][msg]… ; drains the queue
    pub fn next_wakeup_us(&self) -> u64;             // next local tick deadline
    pub fn state(&self) -> &ClientState;
    pub fn stats(&self) -> &NetStats;                // rtt, jitter, lead, rollbacks, max depth, resyncs, kbps
}
```

State machine: `hello` → `AwaitWelcome` → `Welcome` → `Loading` (StateAssembler; buffer Relay frames) → state complete
→ `World::new(cfg, seed)` + `load(state)` → `Predictor::new` → set the initial predicted tick (§5.10.3) → `Running`.
`Kick`/`Reject` → `Closed`. Hash mismatch or decode error → queue `ResyncRequest`, `Resyncing` (keep predicting from
the last confirmed state; the next StateChunk sequence replaces it).

#### 5.10.2 Prediction and rollback (`Predictor`)

```rust
pub struct Predictor {
    world: World,                 // predicted, at predicted_tick
    saved: Vec<World>,            // RING = max_predict + 2 copies, state after tick t at t % RING (alloc at new)
    inputs: [TickInputs; 64],     // per tick: what was used (confirmed if known, else predicted)
    confirmed: [bool; 64],        // tick-tagged with inputs[i].tick
    local: [InputFrame; 64],      // own input per tick
    confirmed_tick: u32, predicted_tick: u32, slot: u8,
}
impl Predictor {
    pub fn new(world: World, slot: u8, max_predict: u8) -> Self;
    /// Predict tick predicted_tick+1 with `own` input and remote = last confirmed input per slot (repeat-last).
    /// Returns false (no step) when predicted_tick − confirmed_tick ≥ window (stall).
    pub fn step(&mut self, own: InputFrame) -> bool;
    /// Queue the own input of a tick ahead of the prediction (input delay); `step_queued` predicts with it.
    pub fn set_local(&mut self, tick: u32, own: InputFrame);
    pub fn step_queued(&mut self) -> bool;
    /// The window (ticks predicted past the confirmed one before a stall): 1..=max_predict (the ring).
    pub fn set_window(&mut self, ticks: u8);
    /// One authoritative tick from a Relay frame (in order). Records it; notes the first mismatch.
    pub fn confirm(&mut self, t: &TickInputs);
    /// If a mismatch was noted: restore saved[m−1], re-simulate m..=predicted with the best inputs, re-save.
    /// Returns ticks re-simulated (0 = prediction was right).
    pub fn reconcile(&mut self) -> u32;
    pub fn hash_at(&self, tick: u32) -> Option<u64>;   // saved[tick].state_hash() if still in the ring
}
```

Rules:
- Prediction matches when the confirmed `TickInputs` equals the predicted one (active mask, sys commands, every
  input, own input included: the server may have replaced a late own input with repeat-last).
- A confirmed tick older than `predicted_tick − RING` cannot happen (stall rule); if it does → resync.
- Hash check: after `reconcile`, for each server hash `(h, hash)` with `h ≤ confirmed_tick`: compare `hash_at(h)`;
  mismatch → `ResyncRequest{Desync, h, client_hash}`, and the session copies `world_at(h)` into its desync dump
  (`ClientSession::desync`, `docs/debug.md`).
- Render: the snapshot writer reads `world` (predicted). Optional visual smoothing of remote-avatar corrections
  (error offset decaying over 100 ms) lives in `bins/wasm`, chunk C14.
- Cost: `step` = `apply + tick + copy_from` (≤ 0.25 ms arena8); `reconcile` ≤ window × that (≤ 4 ms worst, in the
  worker's 10 ms tick budget, §14.1; measured 40 µs native for a 48-tick rollback, `predictor_reconcile_48`).
- Window and input delay (adapted on every `advance` from `ClockSync`, docs/decisions.md):
  - Input delay `D` (0..=4 ticks): the own input sampled now is sent for `input_tick` and simulated D ticks later
    (`set_local` + `step_queued`); the lead controller paces `input_tick`, so the room sees no change. `D` grows by one
    per 4 × dt of RTT (≥ 4 dt → 1, ≥ 8 dt → 2, …) and drops one step only below `D × 4 dt − dt` (hysteresis). LAN
    stays at 0.
  - Window: `ceil((2 × rtt + 20 ms + 4 × jitter + lead target) / dt) + 4 − D`, clamped to `16..=max_predict` (48).
    The 2 × rtt + 20 ms covers one TCP retransmit holding the relay stream; ticks past the window stall and stay owed.

#### 5.10.3 Time sync and lead

- `ClockSync`: `Ping` every 250 ms (4 Hz); sample `rtt = now − client_us`, `server_tick_q8 + rtt/2 / dt` at `now`;
  window of 16, estimate from the minimum-RTT sample; `jitter` = median absolute deviation of RTT from the median
  (a retransmit-held sample does not move it).
- Initial predicted tick: `server_tick_est + ceil((rtt/2 + margin) / dt)`, `margin = max(2 ms, 2 × jitter)`.
- Server feedback: `lead_100us` = minimum over the last 32 input packets of (deadline of the packet's newest tick −
  arrival time). Target = `margin`. `error = lead − target`.
- `LeadController`: `rate = 1 − clamp(error / ((32 + 2 × rtt / dt) × dt), −0.03, +0.03)` (smoothed, EMA α = 0.1;
  the gain spans the feedback delay of 32 packets + one RTT, docs/decisions.md): too early → run
  slower, late → faster. `|error| > 4 × dt` → `snap_ticks` once (run extra ticks now or hold ticks), then resume:
  at once until 120 feedbacks fell within the threshold (start, resume, ticks dropped in a background tab), after
  that only once the error lasted 160 + rtt/dt feedbacks on the same side (a TCP retransmit spike stays in the
  room's 32-input minimum and would snap the clock a full RTT early, then hold it back).
- The local tick clock: `next_tick_us += dt_us / rate`. `advance` runs every due tick (≤ 4 per call; more → snap).
  The browser worker sleeps until `net_next_wakeup_ms` (the next due tick), not on a fixed frame grid.
- Session resume (§5.3.4): the `ClockSync` samples are kept when the tick rate is unchanged. The restart target is
  computed as for a first join; the ticks owed to reach it (`catch_up`) are capped at `MAX_OWED = 64` (the room's
  applied ring, not `max_predict`) and reduced by the confirmed ticks of the resent backlog that move the input tick
  forward. Ticks past the window stall and stay owed. Lead feedback counts once the room's `newest_tick` reaches
  the restart target + 32, so the room's window no longer covers packets sent before the outage.

#### 5.10.4 State-sync client (`Replica`, chunk C12)

`Replica { last: Vec<QEntity> (by id), history: per id ring of 16 (tick, QEntity) }`; applies `StateDelta` records
(delta against `last[id]`, D2), renders every entity at `server_tick_est − interp_ticks` (2 snapshots) by
interpolating the two history entries around it. No prediction in this mode in M6 (§11).
The render time is `server_tick_est − rtt/2 − interp_ticks` (a snapshot of tick T arrives half an RTT after T), never
backwards. Unchanged entities are not sent, so an interpolation spans at most 4 ticks before the newer entry.
`ClientSession` is `Running` right after `Welcome`; its local tick only numbers inputs. In `NetSim`, `write_snapshot`
packs the replica (slot = replicated id; kills and deaths are not replicated, and there are no events).

#### 5.10.5 `bins/wasm` exports (feature `net`, on by default)

The exports are methods of a wasm-bindgen class `NetSim` (like `Sim`): `new NetSim(max_predict)` is `net_create`.
`NetSim` also has the `Sim` surface the engine's `SimRunner` uses (`input_ptr/cap`, `push_inputs`, `write_snapshot`,
snapshot/static/events pointers, `tick` = predicted tick; `step` is a no-op), so the worker and tick loop stay the same.
`push_inputs` latches the newest `Input` command (buttons OR-ed until the next `net_advance`). The slot header and
static region are written at create from a placeholder world of mode 1, so the first frame passes the contract check.

| Export | Meaning |
|---|---|
| `new NetSim(max_predict: u8)` | builds the `ClientSession` (alloc at init); 0 = 48 (`MAX_PREDICT_CAP`) |
| `NetSim.net_fingerprint_lo/hi()` (static) | `net_fingerprint()` halves for `Hello` |
| `net_inbox_ptr() -> u32`, `net_inbox_cap() -> u32` | fixed 16 KiB inbox in wasm memory |
| `net_hello(len: u32, fingerprint_lo: u32, fingerprint_hi: u32, now_ms: f64)` | ticket bytes are in the inbox |
| `net_on_message(len: u32, now_ms: f64) -> u32` | message bytes are in the inbox; returns state code |
| `net_advance(now_ms: f64) -> u32` | runs due ticks with the latched input; returns ticks stepped |
| `net_outbox_ptr() -> u32`, `net_outbox_len() -> u32`, `net_outbox_clear()` | `[len u16][msg]…`, 4 KiB |
| `net_next_wakeup_ms() -> f64` | next local tick |
| `net_stats_ptr() -> u32` | `NetStats` `#[repr(C)]` (all 4-byte fields; layout via `contract_derive`) |
| `net_state() -> u32` | `ClientState` code |
| `net_slot() -> u32` | own slot from `Welcome` |

No unsafe: JS builds the views from `ptr/len` (§4.4 of the main spec).

#### 5.10.6 `@repo/engine` `NetClient` (TS, in the sim worker)

Files: `packages/engine/src/net/net-client.ts`, `net-types.ts` (state codes, a hand-written `NetStats` reader in the
struct's field order until contract_gen emits it).

```ts
// SimConfig.net = NetConfig { url, ticket, maxPredict? } (cloneable, goes to the worker); EngineOptions.onNet(info).
export interface NetClientOptions extends NetConfig { fingerprintLo: number; fingerprintHi: number; onInfo: NetListener }
export class NetClient {
  constructor(sim: NetSimHandle, memory: WebAssembly.Memory, opts: NetClientOptions);   // made by SimRunner.create
  connect(): void;                                  // new WebSocket(url), binaryType = 'arraybuffer'
  advance(nowMs: number): number;   // net_advance + flush
  close(code?: number): void;
}
```

- `onmessage`: `const src = new Uint8Array(ev.data)`; length > inbox cap → close; `inbox.set(src)` (inbox view created
  once, rebuilt when `memory.buffer` changes); `net_on_message(len, performance.now())`.
- Flush after each `advance`: walk the outbox (`[len u16][msg]`), `ws.send(outboxView.subarray(off, off + len))`,
  then `net_outbox_clear()`. Skip sending inputs while `ws.bufferedAmount > 16 KiB` (redundancy covers).
- Allocation: the WebSocket API creates one `ArrayBuffer` per received message and `subarray` one view per send;
  ≤ 3 small objects per tick is the accepted exception to zero-GC (measured in T10). `NetInfo` (state, ws close
  code, stats copy) goes to the page on state changes and at 4 Hz (`{ t: 'net' }` worker message in A/B).
- Tick loop: `SimRunner.tick` calls `NetClient.advance` instead of `step`; the returned (predicted) tick may move by
  ≠ 1, so `TickLoop` re-anchors the epoch after such a wakeup (RESYNC when it moved backwards or by > 4).
- `apps/web` (`src/features/match/`): Quick match (POST request, long poll `waitMs=5000`, then `NetClient.connect`; the lobby
  preloads the renderer chunk and sim wasm), "Open room" (mode `open`: the ticket comes with the POST; a new open room 3 s
  after a match ends), "Dev duel" (mode `duel-dev`, dev builds only), reconnect on close with `POST /matches/{id}/ticket`,
  net stats in the debug overlay. Opened with
  `?online` (`&token=` bearer token, `&api=` base URL, default `http://<host>:7001/v1`). Reconnect (M6) keeps the
  engine: `Engine.netReconnect(url, ticket)` → worker `{ t: 'net-reconnect' }` → `NetClient.reconnect` opens a new
  socket and sends `Hello` with `resume_tick` on the same `NetSim`; tries back off 250 ms / 1 s / 2 s, the fourth
  re-boots the engine with a fresh session.

### 5.11 `bins/loadbot` (`crates/bins/loadbot`, `rb_bin_loadbot`)

Headless bots over real WebSockets. Deps: sim (netcode), `rb_game_ticket` (`sign`, D10), `tokio`,
`tokio-tungstenite`, `futures-util`, `bytes`, `hdrhistogram`, `lexopt`. No serde_json: the report is written by hand.

| File | Contents |
|---|---|
| `src/main.rs` | args → runtime (`--threads`, default cores) → scenario |
| `src/args.rs` | `--server ws://…/play`, `--admin http://…/metrics`, `--scenario arena8\|duel\|arena8-sync\|open`, `--rooms N`, `--ramp R/s`, `--step-every 10s`, `--duration 120s`, `--key <b64 seed> --kid 250` (or env `LOADBOT_KEY`), `--server-id`, `--verify-bots K`, `--input random\|circle\|idle`, `--seed`, `--threads`, `--report out.json`, `--hdr-out PREFIX` (`.hgrm` percentile distributions of RTT and frame gap), `--net-rtt MS --net-jitter MS --net-loss PCT` (a TCP-like delay line per direction in front of the verify bots: ordered, a resent message one RTT + 20 ms late; the report's `client` block has their stalls, rollbacks, depth, freezes, input delay and window) |
| `src/scenario.rs` | fixed or ramp: add rooms (each = mode size bots with one fresh match id) until `--rooms` or the server budget breaks |
| `src/bot.rs` | one task per bot: connect, Hello, Welcome, state, then a tokio interval at tick_hz (phase spread) sending `Input`; decodes `Relay`/`StateDelta`, checks tick continuity, Ping 2 Hz |
| `src/verify.rs` | verify bots run a full `ClientSession` (`Predictor`) and report hash mismatches |
| `src/scrape.rs` | fetch `/metrics` (plain HTTP GET over tokio TCP), parse the few lines needed |
| `src/stats.rs`, `src/input.rs` | per-bot HdrHistograms (2 significant figures) and totals; the input generators |
| `src/report.rs` | aggregate histograms; write `report.json` by hand (`{scenario, rooms, bots, rtt_p50_us, rtt_p99_us, frame_gap_p99_us, kbps_in, kbps_out, disconnects, rejects, desyncs, server: {step_p99_us, publish_p99_us, lateness_p99_us, ticks_dropped, outbox_drops, rooms_per_core}}`) |

The node under test runs `GAME_DIRECTORY=dev`, `GAME_TICKET_KEYS` including the loadbot kid,
`GAME_ALLOW_LOADBOT_KEYS=true`. Ramp stop rule: server `step+publish` p99 > 0.5 ms (8p@60Hz) or lateness p99 > 500 µs
or any `ticks_dropped` (the same 500 µs limits in every scenario). Rooms/core = max stable rooms / shard count. Loadbot itself: ≥ 500 non-verify bots per core.

---

## 6. Concurrency rules (all crates)

1. A shard thread never awaits, never blocks on a channel send, never takes a lock, never allocates or frees (D1).
   Its only blocking call is `recv_timeout` on its own control channel while idle.
2. Shard ↔ tokio exchange only through: `rtrb` SPSC (inputs), `tokio::mpsc` `try_send` behind `trait Outbox` (the shard
   crate graph has no tokio), crossbeam bounded channels (ctl, effects, metrics), and atomics (`rooms`,
   `TickTimeline`).
3. Network I/O (io runtime) and side effects (side runtime) never share a runtime: a slow S3/Redis call cannot starve
   sockets.
4. Locks on the io/side runtimes are `std::sync::Mutex` held for O(1) work and never across `.await`.
5. Command order inside a tick is decided only by the room (`to_commands`: system commands, then slots ascending),
   never by arrival order or a HashMap iteration.
6. The tick log records what was **applied** (`AppliedRing`), never what was received (§16.6 trap 4).
7. A room lives on one shard for its whole life; no migration.
8. Every channel is bounded; there is no unbounded queue anywhere in the server.
9. Panics: each room `step`/`publish` runs under `catch_unwind`; the panic hook never aborts; profile `game-release`
   has `panic = "unwind"`.
10. The API never calls a game node synchronously; only through the directory (§16.5).

---

## 7. Allocation rules

| Crate / path | Rule | Verified by |
|---|---|---|
| `rb_sim_netcode` encode/decode | zero alloc; caller buffers | T1 counting allocator |
| `rb_sim_netcode::client` `advance`, `on_message` (Running) | zero alloc after `Predictor::new` / `StateAssembler::begin` | T8 |
| `rb_game_room` `join`, `leave`, `step`, `publish` | zero alloc after `Room::new`; one tolerated arena regrow per slow client (counted) | T3 |
| `rb_game_shard` loop | zero alloc and zero free after start (D1) | T4 |
| `rb_game_net`, `rb_game_host`, `rb_game_app` | alloc allowed; keep the input path to tungstenite's own buffer | review |
| `bins/wasm` net path | zero alloc in Rust per tick; TS: ≤ 3 small objects per tick (WebSocket API) | T10 |
| `bins/loadbot` | alloc allowed; bots reuse per-bot buffers to keep the bot cheap | L1 |

Capacities are fixed at construction from `ModeSpec`/`RoomConfig`: players, entities, ring sizes (input 64, applied 64,
hash 64, lead window 32), arena bytes, state buffer (`state_size_max`).

---

## 8. Perf budget (§16.6, measured by §10)

The 100p column is measured by B3 on the encoder with the synthetic crowd (flag F3); arena8-sync (8p @ 30 Hz) is
measured by L2. It was planned to cost at most the relay column; measured, it costs more (publish p99 32 against 7 µs,
220 against 280 stable rooms per core, downlink 2.8 against 1.3 KB/s per client, docs/performance.md), still inside
every absolute limit below.

| Item | 8p @ 60 Hz (relay, demo) | 100p @ 20 Hz (state sync) |
|---|---|---|
| Sim per tick (`World::tick`) | 0.1–0.2 ms (online world without decor: expect ≪ 0.1 ms) | 1–3 ms (n/a: no 100p world yet, F3) |
| Room `step` p99 | ≤ 0.4 ms | ≤ 4 ms (F3) |
| Room `publish` (encode + send) | ≤ 40 µs (≤ 5 µs/client) | 2–5 ms (≤ 50 µs/client) |
| Shard overhead per room tick | ≤ 5 µs | ≤ 20 µs |
| Tick lateness | p99 ≤ 100 µs, p99.9 ≤ 500 µs | same |
| Rooms per core (shard thread) | **30–60**, rated 40 (busy ≤ 75 %) | **5–7** |
| io messages | ~960/s per room; ≤ 5 µs io CPU per message | ~4k pkt/s per room |
| Bandwidth down per client | ≤ 8 KB/s (relay frames ~15–60 B × 60) | ≤ 12 KB/s (600 B × 20) |
| Bandwidth up per client | ≤ 3 KB/s (Input 26 B × 60 with redundancy 2) | ≤ 1 KB/s |
| Room out total | ≤ 64 KB/s | ≤ 10 Mbit/s |
| Server memory per room (besides world) | ≤ 256 KiB | ≤ 4 MiB |
| Steady-state RSS growth | 0 | 0 |
| Ticket verify / admission | ≤ 60 µs / ≤ 200 µs | same |
| Client: predict step / worst rollback (16 ticks) | ≤ 0.25 ms / ≤ 4 ms in the worker | n/a (interpolation) |
| Client: decode per message | ≤ 5 µs | ≤ 200 µs |
| Input → confirmed at client | RTT + ≤ 1 tick | n/a |

The zone-MMO row of §16.6 (2k players, encode pool, cells) is out of scope.

---

## 9. Implementation chunks

Done for every chunk: `pnpm check` green + `cargo build` of the touched crates (+ wasm build for sim/wasm crates,
`vite build` for web chunks), PR to `main`, no slow tests (those are §10). Suggested agent per the run's rules.

| # | Chunk | Crates / files | Depends on | Agent |
|---|---|---|---|---|
| C0 | **Sim additions A-1..A-4** (§2): `state_size_max`/`save_into`/`load`, `copy_from`, `RULES_VERSION`, with a round-trip check (save → load → equal `state_hash`) in the PR | `rb_sim_world` | client M1 world | sonnet medium |
| C1 | **netcode core**: `bits`, `error`, `msg`, `input`, `relay`, `state`, `hash`, `timeline`, wire fingerprint; workspace deps (postcard), `SIM_TRANSITIVE_ALLOWED` update | `rb_sim_netcode` | C0 (types only) | sonnet medium |
| C2 | **client netcode logic**: `clock`, `client/{mod,predict}` | `rb_sim_netcode` | C1 | opus high |
| C3 | **ticket**: signer, verifier, directory DTOs, keygen example; `ed25519-dalek` dep | `rb_game_ticket` | — | sonnet low |
| C4 | **room, relay mode**: config, player, outbox trait, jitter, applied ring, arena, `step`, `publish`, join/leave/reconnect, effects | `rb_game_room` | C1 | opus high |
| C5 | **shard**: thread, ctl, effects, timer, catch-up + epoch shift, catch_unwind, metrics pipe | `rb_game_shard` | C4 | opus high |
| C6 | **net (WS)**: transport traits, ws driver, session reader/writer, limits, `Admission` trait | `rb_game_net` | C1 | opus medium |
| C7 | **host**: ports, admission, router, room builder, `TokioOutbox`, effects pump/dispatcher, heartbeat, metrics, admin HTTP, drain flag | `rb_game_host` | C3, C5, C6 | opus high |
| C8 | **app + bin**: config, modes, adapters (verifier, cache directory, dev directory, log sink, noop replay), observability, `bins/game` (runtimes, allocator, OS hook, panic hook, signals), `docker/game.Dockerfile`; check-structure `GAME_BINS.loadbot` edge (D10) | `rb_game_app`, `rb_bin_game`, tools | C7 | sonnet medium |
| C9 | **matchmaking module**: domain/app/infra/http, migration, config group, `rb_app` wiring, cron job registration, `.env.example` dev keys | `rb_mod_matchmaking`, `rb_app`, `rb_kernel_config` | C3 | sonnet medium |
| C10 | **client wiring**: `bins/wasm` `net_*` exports, `@repo/engine` `NetClient`, `apps/web` match feature + overlay stats | `rb_bin_wasm`, `packages/engine`, `apps/web` | C2, client M2 (engine worker) | sonnet medium |
| — | **M5 done**: two browsers join one `duel-dev` match via API tickets and see each other move (manual check in the C10 PR; automated in T10). | | C8, C9, C10 | |
| C11 | **netcode state sync**: `quant`, `delta`, `interest` | `rb_sim_netcode` | C1 | opus high |
| C12 | **state-sync mode**: netcode `sync` + `testkit`, room `sync_mode` + arena8-sync mode; client `Replica` + interpolation + wasm export switch | `rb_game_room`, `rb_sim_netcode::client`, `rb_bin_wasm` | C4, C11, C2 | opus high |
| C13 | **loadbot** | `rb_bin_loadbot` | C1, C2 (verify bots), C3, C8 | sonnet medium |
| C14 | **client polish**: correction smoothing for remote avatars, reconnect UX, net debug overlay graphs | `rb_bin_wasm`, `apps/web` | C10 | sonnet low |

Parallel waves: **W1** C0, C1, C3, C9 · **W2** C2, C4, C6, C11 · **W3** C5, C10 (needs engine) · **W4** C7, C12 · **W5**
C8, C13 · **W6** C14. C9 is independent of the game crates after C3.

---

## 10. Test, bench and load tickets (after the chunks)

| # | Ticket | What | Gate |
|---|---|---|---|
| T1 | netcode unit + golden | bit IO edge cases (1–32 bits, alignment, overrun); `Input`/`Relay`/`StateDelta`/control round trips; property tests (proptest, dev-dep) for random `TickInputs` sequences and entity deltas; **golden wire vectors** committed (`tests/golden/*.bin`) tied to `WIRE_FINGERPRINT`; no-alloc assertions | `gates:game` |
| T2 | fuzz | `cargo fuzz` targets: `decode_input`, `RelayReader`, `DeltaReader`, `decode_control::<Hello>`, `TicketVerifier::verify` (no panic, bounded time); seed corpus from T1 goldens; crate `apps/rust-api/fuzz` (outside the workspace, nightly) | manual / nightly (`workflow_dispatch` only) |
| T3 | room | jitter buffer (late, missing → repeat-last → neutral, early, duplicate); join/leave/reconnect/replace; grace → Leave; empty close; outbox Full/Closed → range, resync, kick after 2 s; `needs_state` chunking; hash every 30; `match_ticks` → MatchEnded (scores = kills) kept until sent; **counting-allocator test** over `step` + `publish` after warm-up; **§8 test**: room with simulated lag/jitter/drops gives the same `state_hash` sequence as a direct replay of its `AppliedRing` | `gates:game` |
| T4 | shard | fake rooms: deadline order, phase stagger, catch-up ≤ 3, epoch shift and `ticks_dropped`, `catch_unwind` isolates one room (others keep ticking), effects retry when the channel is full, metrics ping-pong; no-alloc loop (counting allocator around the thread) | `gates:game` |
| T5 | ticket | sign/verify, expiry boundary, unknown kid, tampered body/sig, wrong server, malformed lengths, key rotation (2 kids) | `gates:game` |
| T6 | host + net integration | in-process host (dev directory) on ephemeral ports + tokio-tungstenite clients: two clients play 600 ticks and their confirmed hashes match the server; rejects (proto, fingerprint, bad ticket, expired, wrong server, draining, busy); oversize message and text frame → kick; a flood past the rate limit is dropped (no kick); slow reader dropped (by `write_timeout` or `Kick{SlowConsumer}`, §5.3.2); `/metrics` and `/healthz` answer | `gates:game` |
| T7 | matchmaking | API test harness (testkit DB + memory cache): enqueue → form → poll returns a ticket the game verifier accepts; one queued per user; cancel; expiry; min players after wait; no server → stays queued; draining server skipped; rejoin rules; production config without key fails | `gates:rust` |
| T8 | client netcode | `Predictor` against a server model: wrong remote predictions converge to the server hash; own late input replaced by repeat-last is reconciled; max_predict stall; resync path; `ClockSync`/`LeadController` simulation with ±200 ppm drift, 0–40 ms jitter, 20–200 ms RTT: lead error settles within 2 s and stays ≥ 0 at p99; no-alloc in `advance`/`on_message` | `gates:game` |
| T9 | native ↔ wasm netcode | the relay replay of T3 decoded and simulated in wasm (Node) gives the same hash sequence as native (extends the M4 gate): `crates/game/room/tests/fixtures/net-replay.txt`, recorded by `client_e2e.rs` and replayed by `scripts/check-wasm-hash.mjs`; `check-sim-build` covers `rb_sim_netcode` | `gates:game` |
| T10 | Playwright two clients | two browser contexts: quick match `duel-dev`, both reach Running, each sees the other move, no console errors, overlay shows rtt; tier A and B; a GC/allocation check over 10 s of play on the net path | `gates:web` |
| B1 | netcode benches (criterion) | `encode_tick_block`, `write_relay`, relay decode, `decode_input`, `DeltaWriter` 1 000 entities, `Grid::rebuild`, `select_top`, `Predictor::reconcile` 16 ticks | `bench-gate` baseline |
| B2 | room + shard bench | 40 arena8 rooms on one shard with in-memory outboxes and synthetic inputs: step/publish p50/p99, lateness, busy %; same with 40 arena8-sync rooms | `bench-gate` baseline |
| B3 | state-sync encoder at 100p @ 20 Hz | `SyncEncoder` + `Grid` + `DeltaWriter` over `testkit::Crowd` (100 avatars + 900 entities, 100 clients, 600 B budget): per-tick encode ≤ 2–5 ms on one core, bytes/client, entities sent/client | `bench-gate` baseline |
| L1 | loadbot arena8 | ramp until the stop rule; record rooms/core, io CPU per shard core, bandwidth, lateness; writes the baseline JSON `bench-gate` compares (X % regress) | `bench-gate` |
| L2 | loadbot arena8-sync | 8p @ 30 Hz state sync over real sockets: publish cost, bytes/client vs budget, interpolation gaps at the bots, rooms/core | `bench-gate` |
| L3 | soak | 1 h at rated load: RSS flat (jemalloc stats), no arena regrow, no ticks dropped, no desync from verify bots | manual |
| L4 | network chaos | Linux `tc netem` (latency 30–150 ms, jitter 10–40 ms, loss 0–2 % → TCP retransmit stalls): rollback depth histogram, mispredict rate, resyncs, slow-consumer kicks, lead controller stability | manual |
| L5 | allocator compare | jemalloc vs mimalloc on L1 (`--features mimalloc`) | manual, recorded in decisions |

---

## 11. Open items and flags

1. **F1 (client spec owner):** in online mode the worker runs the authoritative world with `deco_count = 0` and keeps
   render decor in a second, local, deco-only `World`. The `SnapshotWriter` must pack players and projectiles from
   the predicted world (`net_world()`) and decor from the local one into one slot. client.md §7 has one `Sim` with one
   world, so it needs an online variant (`Sim::new_online` or a `NetSim` wrapper). The worker loop calls
   `net_advance` instead of `Sim::step` when online; own input comes from the same `InputMerger` (OR-ed buttons) as
   an `InputFrame`. `NetStats` uses the `Layout` derive.
2. **F2 (world owner):** additions A-1..A-4 to `rb_sim_world` (§2, chunk C0). They are additive and change no
   M1–M3 behavior.
3. **F3 (coordinator):** the client.md world is fixed at `MAX_PLAYERS = 8` (u8 masks, `[_; 8]` arrays, the render
   contract's `PlayerStats[8]`), so a real 100-player state-sync room needs a contract change. Until that is decided,
   the §16.6 100p row is met on the encoder (B3) and the real room path runs at 8 players (L2).
4. State-sync own-entity prediction (needs a sim API to step one avatar, or full-world prediction with server
   correction) is not designed here; M6 ships interpolation-only for that mode.
5. Datagram transport (WebTransport, M11): add `BaselineMode::Acked` (history ring of 32–64 quantized frames,
   per-entity baseline age in the record), ack-based relay ranges, redundancy 4.
6. StateChunk compression (e.g. a sim-allowlisted LZ4) if a mode's state exceeds ~32 KB.
7. TLS: terminated by the ingress/LB in M5/M6; an in-process `rustls` feature on `WsListener` later.
8. Server discovery beyond a static list (D8): Agones/registry when §19 q6 is decided.
9. `MAX_PLAYERS = 8` fixes the relay masks to `u8`; a 16-player relay mode means `u16` masks and a proto bump.
