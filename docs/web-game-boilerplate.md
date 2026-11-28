# Game Boilerplate: Rust (WASM) + Three.js / PixiJS + Rust game server

> Tài liệu liên quan: [decisions.md](decisions.md) (nhật ký quyết định).
> Mục tiêu: boilerplate **performance-first** cho web game. Rust lo simulation, chạy trong Worker ở client và trên **server authoritative** riêng. TypeScript lo render (Three.js cho 3D **hoặc** PixiJS cho 2D, chọn lúc scaffold), UI và input.
> Phạm vi: client + shared sim + **game server** (mục 16). Meta-game (matchmaking, leaderboard, lịch sử trận) là module REST thường trong `bins/api`.
> Convention: **toàn bộ Rust nằm trong `apps/rust-api`**. Một Cargo workspace, một `Cargo.lock`, crate `rb_<group>_<name>`, folder snake_case, `pnpm generate` / `pnpm gen` / `gates:*`. Đặt tên theo vai trò: chữ `game` chỉ dùng khi nó phân biệt được (group `game` là phần chỉ chạy trên server).
> Ngày: 2026-11-27 · **v4** (xem Changelog cuối file).

---

## 1. Nguyên tắc

1. **Sim sở hữu toàn bộ state.** Frontend không tính, không lưu state authoritative.
2. **Commands in, snapshots out.** Frontend chỉ đổi thế giới bằng `Command`. Sim chỉ xuất snapshot read-only.
3. **Crate sim thuần:** không I/O, không wall clock, không random trừ RNG có seed, **không biết camera, WASM hay renderer**. Test và benchmark native được, dùng chung với server.
4. **Deterministic được ép bằng tool:** luật clippy, wrapper toán học, và test so hash **native với wasm**. Phạm vi cam kết ghi rõ ở mục 8.
5. **Render contract có version và fingerprint.** Layout byte định nghĩa một lần trong Rust, TS được generate. Lệch version hoặc fingerprint thì báo lỗi ngay.
6. **Chọn renderer lúc scaffold, không chọn lúc runtime.** Hai renderer cùng đọc một contract, nhưng mỗi game chỉ mang một renderer.
7. **Zero GC trong vòng lặp nóng.** Không cấp phát mỗi frame ở cả Rust lẫn TS.
8. **Decision owners:** mỗi quyết định thuộc về đúng một module (mục 13).
9. **Mặc định đơn giản, nâng cấp khi cần:** stable Rust, WASM không có thread. Thread và rayon là tier opt-in.
10. **Server game độc lập với web stack:** process riêng (`bins/game`), không import axum/sqlx/utoipa/hub realtime của web. Chỉ nói chuyện với API qua **port** (trait) và Redis/queue.
11. **Không có `unsafe`:** giữ `unsafe_code = "forbid"` của workspace. JS tự tạo view trên `memory.buffer` từ `ptr/len` mà Rust export.

---

## 2. Stack

| Layer | Mặc định | Opt-in |
|---|---|---|
| Sim core | Rust **stable**, `glam` (feature `scalar-math` trong sim), ECS: tự viết SoA hoặc `hecs` | `bevy_ecs` |
| Toán deterministic | `libm` qua wrapper `math` (kernel) | fixed-point cho logic cần chặt |
| Physics | không có | `rapier2d`/`rapier3d` + **`enhanced-determinism`** |
| Bridge | Worker + **memcpy vào SharedArrayBuffer thường** | WASM threads + `wasm-bindgen-rayon` (nightly) |
| Codegen | **derive tự viết** (offset, stride, fingerprint) + `ts-rs` cho `Command`/enum | |
| Render 3D | Three.js (`three/webgpu`): WebGPU qua storage buffer, WebGL2 qua instanced attribute | BatchedMesh cho mesh đa dạng |
| Render 2D | PixiJS v8 **WebGL (mặc định)**, custom instanced `Mesh` | WebGPU backend khi Pixi bỏ nhãn experimental |
| UI | DOM overlay (Svelte/Solid/vanilla), HUD 10–15 Hz | |
| Build web | Vite + `vite-plugin-wasm`, COOP/COEP ở dev server | |
| Test | `cargo test`, bench headless, Vitest, Playwright (smoke + FPS), `bins/loadbot` | |
| Server runtime | std::thread shard (sim) + tokio "io" + tokio "side" | pin core (static CPU manager) |
| Server transport | WebSocket binary (`tokio-tungstenite`/`fastwebsockets`) | WebTransport (`wtransport`), WebRTC (`str0m`) |
| Wire format | `postcard` (control), **delta codec bit-packed tự viết** (snapshot) | |
| Queue nội bộ server | `rtrb` (SPSC), `crossbeam-channel`, `tokio::mpsc` (`try_send`) | |
| Allocator server | `tikv-jemallocator` | `mimalloc` (bench so sánh) |

---

## 3. Cấu trúc thư mục (gộp vào `apps/rust-api`)

```
.
├── apps/
│   ├── rust-api/                          # Cargo workspace có sẵn, MỘT Cargo.lock cho cả API, server game, wasm
│   │   ├── Cargo.toml                     # thêm profile wasm-release, game-release (mục 9). [profile.release] của API giữ nguyên
│   │   ├── deny.toml                      # cargo-deny: [[bans.features]] ép glam scalar-math, rapier enhanced-determinism
│   │   └── crates/
│   │       ├── kernel/ infra/ modules/ app/          # có sẵn (API). Game KHÔNG import
│   │       ├── modules/{matchmaking,leaderboard,match_history}   # meta-game = module REST thường
│   │       ├── sim/                       # rb_sim_*: deterministic, DÙNG CHUNG server + wasm (clippy.toml riêng)
│   │       │   ├── math/                  # sin/cos/atan2/powf... qua libm (fixed-point opt-in)
│   │       │   ├── rng/                   # PRNG có seed, state serialize được
│   │       │   ├── contract/              # Command, id, layout render #[repr(C)], version, fingerprint
│   │       │   ├── contract_derive/       # proc-macro sinh offset/stride/fingerprint + TS (chạy trên host)
│   │       │   ├── world/                 # World, apply, tick, state_hash, checkpoint codec
│   │       │   │   ├── tests/             # determinism, replay golden, no-alloc
│   │       │   │   └── benches/
│   │       │   └── netcode/               # wire message, input frame, quantize, delta codec, baseline/ack,
│   │       │                              # toán clock-sync, prediction ring. KHÔNG I/O
│   │       ├── game/                      # rb_game_*: chỉ chạy trên server (mục 16)
│   │       │   ├── ticket/                # join ticket, Ed25519 sign/verify (dùng chung với modules/matchmaking)
│   │       │   ├── room/                  # Room chạy đồng bộ: World, jitter buffer, interest, encode cho từng client, tick log
│   │       │   ├── shard/                 # std::thread: N room, deadline scheduler, queue, catch_unwind, histogram
│   │       │   ├── net/                   # tokio: trait Transport, driver ws/wt (feature), handshake, session
│   │       │   ├── host/                  # dựng shard + net + effects dispatcher; khai báo trait port + Providers; drain
│   │       │   └── app/                   # adapter của port → rb_infra_* (rb_app riêng của game), config figment riêng
│   │       └── bins/
│   │           ├── api/ worker/ cli/      # có sẵn
│   │           ├── game/                  # rb_bin_game: main, runtime, pin, allocator, signal
│   │           ├── wasm/                  # rb_bin_wasm: cdylib cho browser (snapshot writer, culling, slot ring, prediction client)
│   │           └── loadbot/               # rb_bin_loadbot: bot headless (netcode + tokio) để đo ngân sách
│   └── web/                               # Vite + TS (client game)
│       └── src/{app,features,shared,main.ts}
│
├── packages/
│   ├── contract/                          # @repo/contract: TS type + offset GENERATED (gitignore)
│   ├── sim-wasm/                          # @repo/sim-wasm: output wasm-bindgen GENERATED (gitignore, chỉ commit package.json)
│   ├── engine/                            # @repo/engine: worker host, slot ring, input ring, clock, recovery, netclient
│   └── renderer/                          # @repo/renderer: sinh ra từ template đã chọn
│
├── templates/renderer-three/  templates/renderer-pixi/
├── docs/{architecture.md, render-contract.md, netcode.md, performance.md, browser-support.md, adr/}
├── docker/game.Dockerfile                 # image riêng cho bins/game (cargo chef cook -p rb_bin_game)
└── scripts/
    ├── gen/targets/game.mjs               # `pnpm gen game --renderer three|pixi`, `pnpm gen system <name>`
    ├── check-contract.mjs                 # fingerprint đã commit khớp Rust; layout đổi thì version phải bump
    ├── check-sim-build.mjs                # so `cargo tree -e features` của rb_sim_* dưới bin game và bin wasm
    └── bench-gate.mjs                     # tick time native, FPS Playwright, loadbot
```

- **Không đặt sim trong `kernel/`:** luật "kernel được phụ thuộc kernel" sẽ cho sim kéo `rb_kernel_core` (chrono, serde_json, validator).
- **Một Cargo.lock** đảm bảo server và wasm dùng cùng phiên bản glam/libm/postcard. Nhưng cùng phiên bản chưa có nghĩa là cùng build, xem mục 8.
- **`rb_sim_netcode` dùng chung** để client giải mã bằng đúng đoạn code server mã hóa.

### 3.1 Thư viện và các bin

| | `rb_sim_*` | `bins/wasm` | `rb_game_*` + `bins/game` | `bins/api` + `modules/{matchmaking,…}` |
|---|---|---|---|---|
| Loại | thư viện deterministic | cdylib cho browser | process server game | process REST có sẵn |
| Làm gì | luật game, netcode thuần | worker API, snapshot writer, culling, prediction | room, shard, transport, tick log | ghép trận, cấp ticket, leaderboard, ghi DB |
| I/O / async | ❌ | web API | ✅ (chỉ ở net/host/app) | ✅ |
| Luật deterministic | ✅ | ❌ (ngoài `state_hash`) | ❌ | ❌ |

### 3.2 Luật phụ thuộc

| Crate | tokio / async | std::thread | alloc trong tick | HashMap | wall clock | serde_json | rb_kernel / rb_infra / axum / sqlx |
|---|---|---|---|---|---|---|---|
| `sim/*` | ❌ | ❌ | ❌ (capacity cố định, chỉ grow lúc spawn) | ❌ | ❌ | ❌ | ❌ |
| `game/ticket` | ❌ | ❌ | n/a | ✅ | truyền vào | ❌ | ❌ |
| `game/room` | ❌ | ❌ | ❌ (có test) | ✅ nhưng không quyết định thứ tự command | ❌ (tick/timestamp truyền vào) | ❌ | ❌ |
| `game/shard` | ❌ | ✅ | ❌ trong loop | ✅ | `Instant` | ❌ | ❌ |
| `game/net`, `game/host` | ✅ | ❌ | ✅ | ✅ | ✅ | ❌ | ❌ |
| `game/app`, `bins/game` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | chỉ những crate an toàn (mục 16.4) |
| `modules/matchmaking` | (như module) | | | | | | chỉ thêm `rb_game_ticket` |

**Cách ép buộc:**
1. **Mở rộng `tools/check_structure`** (đã đọc `cargo metadata`): thêm group `sim` và `game`, khai báo cạnh phụ thuộc hợp lệ, allowlist dependency ngoài cho từng group (giống `PORT_EXTERNAL_ALLOWED`). Hiện script báo lỗi khi gặp group lạ, nên bắt buộc phải sửa.
2. **Kiểm tra bắc cầu (transitive):**
   - `cargo tree -p rb_sim_world --target wasm32-unknown-unknown -e normal` so với allowlist.
   - `cargo tree -p rb_game_room` và `-p rb_game_shard` không được có tokio.
   - `cargo check -p rb_sim_world --target wasm32-unknown-unknown`.
   - Không dùng `bans.deny` + `wrappers` cho tokio, vì phía API có hàng chục crate dùng tokio hợp lệ.
3. **cargo-deny `[[bans.features]]`:** glam bắt buộc `scalar-math` (cấm SIMD), Rapier bắt buộc `enhanced-determinism`.
4. **clippy.toml** (mục 8): `crates/sim/clippy.toml` và `crates/game/room/clippy.toml`.
5. **Alloc:** test bọc `room.tick()` và `world.tick()` bằng counting allocator (`assert_no_alloc`/`stats_alloc`, dev-dep) sau warm-up.

### 3.3 Quy ước bổ sung của phần game (ghi rõ)

| Quy ước chung | Cách xử lý | Lý do |
|---|---|---|
| `unsafe_code = "forbid"` | **Giữ nguyên, không ngoại lệ.** Rust export `snapshot_ptr()/snapshot_len()`, JS tạo `Float32Array`/`Uint32Array` trên `memory.buffer` | `#![allow]` không ghi đè được `forbid`, và Cargo không cho kết hợp `lints.workspace = true` với key khác |
| Không commit file generated | Commit **`contract.fingerprint`**, không commit TS hay wasm generated | gate cần mốc để phát hiện layout đổi |
| Chiều sinh type | **Render contract và netcode chảy Rust → TS** | layout byte xuất phát từ `#[repr(C)]` Rust |
| `[profile.release]` chung | Thêm `wasm-release` và `game-release` (mục 9), giữ nguyên profile của API | `panic = "abort"` chung sẽ giết mọi trận trên node khi một room panic |
| Dockerfile dùng `cargo chef cook --release` cả workspace | `docker/game.Dockerfile` riêng | không kéo dependency của API vào image game |
| `check:rust` chỉ lint native | Thêm clippy `--target wasm32-unknown-unknown` cho `sim/*` và `bins/wasm` | luật phải chạy trên cả hai target |

### 3.4 Scripts tích hợp

- `pnpm generate`: thêm `rust-api#build:wasm` (→ `@repo/sim-wasm`) và codegen contract (→ `@repo/contract`).
- `pnpm gen game --renderer three|pixi`: scaffold game từ template. `pnpm gen system <name>`: thêm system vào `rb_sim_world`.
- `turbo.json`: task `build:wasm` có `inputs: ["crates/sim/**", "crates/bins/wasm/**", "Cargo.lock"]` và `outputs: ["../../packages/sim-wasm/**"]`. Rust không đổi thì lấy từ cache.
- `pnpm dev`: `cargo watch` build wasm profile dev, Vite reload worker.
- Gate tách theo đường dẫn:
  - `gates:game`: `sim/**`, `game/**`, `bins/{game,wasm,loadbot}`. Gồm clippy native và wasm32, test, `check-contract`, `check-sim-build`, `bench-gate`.
  - `gates:rust`: phần API còn lại.
  - `gates:web`: typecheck, Playwright.

### 3.5 Hướng phụ thuộc

```
rb_sim_{math,rng,contract} ◄── rb_sim_world ◄── rb_sim_netcode
        ▲                            ▲                ▲
        │                 ┌──────────┴────────┐       │
   bins/wasm ─────────────┘                   │       │
                              rb_game_room ───┘───────┘ ◄── rb_game_shard ◄── rb_game_host ◄── rb_game_app ◄── bins/game
                              rb_game_ticket ◄── modules/matchmaking, rb_game_app        rb_game_net ◄──┘
                                                                     rb_game_app ──► rb_infra_{security,cache,storage,observability,queue[redis]}

@repo/contract + @repo/sim-wasm ◄── @repo/engine ◄── @repo/renderer ◄── apps/web   (TS)
```

---

## 4. Runtime flow

```
┌──────────── Main thread ────────────────────────────┐       ┌──────── Sim Worker ──────────────────────────┐
│ rAF loop (@repo/engine)                         │       │ bins/wasm (WASM, không có thread)          │
│  1. Atomics.load(latest) → slot + seq                │       │ fixed tick (30/60 Hz), clock riêng            │
│  2. chọn prev/curr theo render_time = now - 1 tick   │       │  1. drain input ring → Command + camera       │
│  3. Atomics.store(held, mask prev|curr)              │◄─SAB──│  2. World::apply(cmds); World::tick(dt)       │
│  4. kiểm tra seq (chống tear) → renderer.draw(...)   │       │  3. snapshot::write vào buffer WASM nội bộ    │
│  5. HUD đọc channel stats, 10–15 Hz                  │       │     (culling theo camera + margin)            │
│ input + camera → input ring (SAB) ──────────────────►│       │  4. chọn slot ∉ {latest, held} → memcpy       │
└──────────────────────────────────────────────────────┘       │  5. Atomics.store(latest, slot|seq)           │
                                                               └───────────────────────────────────────────────┘
```

### 4.1 Slot ring (thay cho triple buffer)

Triple buffer chỉ cho reader **một** slot riêng. Nhưng nội suy cần giữ **hai** (prev và curr), nên khi sim chạy từ 2 tick trở lên trong một frame thì worker sẽ ghi đè lên slot reader đang đọc. Giải pháp:

- **4 slot** trong SAB. Mỗi slot có header gồm `seq_begin`, `tick`, `sim_time`, …, `seq_end`.
- **`latest`** (Atomics) gồm slot index và seq, do worker ghi.
- **`held`** (Atomics, bitmask) gồm các slot reader đang giữ, do main ghi **trước khi** đọc.
- Writer chọn slot **không phải `latest` và không có trong `held`**. Với 4 slot, reader giữ tối đa 2 và latest chiếm 1, nên luôn còn ít nhất 1 slot trống.
- **Chống tear:** writer ghi `seq_begin = s`, ghi data, rồi ghi `seq_end = s`. Reader so `seq_begin == seq_end`, nếu lệch thì bỏ frame đó và dùng frame cũ.
- **Tối ưu (M5):** giữ `prev` trên GPU (ping-pong 2 GPU buffer, chỉ upload `curr`). Khi đó reader chỉ giữ 1 slot.

### 4.2 Thời gian và nội suy

- Header mỗi slot có `tick` và `sim_time = tick × dt`.
- Worker gửi một lần lúc khởi động mốc `performance.timeOrigin + performance.now()`. Main quy đổi sang đồng hồ của mình, vì `timeOrigin` của worker và main khác nhau.
- Main render **trễ 1 tick**: `render_time = sim_now − dt`. Chọn prev/curr bao quanh `render_time`, rồi `alpha = (render_time − prev.sim_time) / dt`.
- Tab bị ẩn khiến rAF dừng: worker pause hoặc giảm tick, khi tab hiện lại thì nhảy thẳng tới `latest`, không nội suy qua khoảng trống.

### 4.3 Bridge: các tier

| Tier | Điều kiện | Cơ chế | Copy |
|---|---|---|---|
| **A. Mặc định** | `crossOriginIsolated` | WASM stable trong worker, mỗi tick **memcpy** snapshot (~1–2 MB, < 1 ms) vào slot ring SAB | 1 memcpy/tick, 0 postMessage |
| **B. Fallback** | không có COOP/COEP (iframe portal, host chặn header) | copy ra `ArrayBuffer` từ **pool ≥ 4**, `postMessage` **transfer**, main trả buffer về sau khi hết dùng làm prev | 1 copy/tick + transfer |
| **C. Threads (opt-in)** | A + cần sim song song | shared WASM memory, rayon, nightly (mục 9) | 0 |
| **D. Inline (debug/test)** | debug | WASM trên main thread | không áp dụng |

- Không thể transfer bộ nhớ WASM, nên tier B **luôn có copy**.
- Main thread giữ prev và curr, nên pool tier B cần tối thiểu 3–4 buffer.
- `@repo/engine` load `@repo/sim-wasm` (bản thường hoặc bản `threads/`) và phát hiện tier qua `crossOriginIsolated` + `wasm-feature-detect`. Code game không cần biết đang chạy tier nào.

### 4.4 Bộ nhớ

- Cấp phát trước toàn bộ buffer snapshot trong WASM, **pointer không bao giờ đổi** (không `Vec::push` vượt capacity).
- **Không có unsafe:** Rust chỉ export `snapshot_ptr()`/`snapshot_len()`. `@repo/engine` tạo view `new Float32Array(memory.buffer, ptr, len)` rồi memcpy sang slot ring.
- Đặt `initial` memory gần với `maximum` cho tier C.
- Shared memory sau khi grow không bị detach, nhưng **SAB cũ giữ nguyên length cũ**. Tier C kiểm tra `memory.buffer.byteLength` mỗi frame và dựng lại view khi thay đổi.
- `--max-memory` là trần cứng. Đặt theo hạng máy yếu nhất được hỗ trợ (mobile).

### 4.5 Recovery

- **Worker crash/panic:** `console_error_panic_hook`, worker báo `fatal`. Engine hiện overlay lỗi, cho reload từ save gần nhất.
- **WebGPU device lost:** renderer dựng lại device và tài nguyên GPU từ `static` channel và asset cache.
- Lỗi được gửi vào telemetry (mục 12).

---

## 5. Render contract

### 5.1 Channels

| Channel | Layout mỗi phần tử | Tần suất |
|---|---|---|
| `header` | `seq_begin, contract_version, fingerprint, tick, sim_time, count, flags, …, seq_end` | mỗi tick |
| `instances` | **stable slot index**: `x, y, z, rot, kind:u32, anim:u32, tint:u32, flags:u32` (bit 0 = visible) | mỗi tick |
| `static` | geometry tĩnh (road, tile, building) + `version` | khi `version` đổi |
| `events` | one-shot: hit, explode, sound (ring) | mỗi tick |
| `stats` | số liệu HUD | mỗi tick, HUD tự throttle |

### 5.2 Danh tính entity (bắt buộc để nội suy đúng)

- `instances` dùng **chỉ số slot ổn định**: phần tử i ở prev và ở curr luôn là cùng một entity. Entity bị huỷ hoặc ngoài camera thì `visible = 0`, không bị nén mảng lại.
- Slot được tái sử dụng thì tăng `generation`. Renderer thấy generation đổi thì **không nội suy**, nhảy thẳng tới vị trí mới.
- Tối ưu khi rất đông entity: danh sách visible đã nén liền mạch, mỗi phần tử kèm `entity_id + generation`, renderer nội suy theo id. Chỉ làm khi profile chứng minh cần.

### 5.3 Kiểu dữ liệu và view

- Struct `#[repr(C)]`, mọi field 4 byte. TS tạo **hai view trên cùng buffer**: `Float32Array` cho field f32 và `Uint32Array` cho field u32. Offset lấy từ code generated.
- Gửi **raw state** (vị trí, góc), không gửi ma trận 16 float.

### 5.4 Codegen

- `contract_derive` (proc-macro hoặc `build.rs`) dùng `core::mem::offset_of!` để sinh:
  - `@repo/contract`: hằng số offset, stride, `RENDER_CONTRACT_VERSION`, `FINGERPRINT`, hàm tạo view
  - `contract.fingerprint`: được commit
- `ts-rs` chỉ dùng cho type `Command` và enum (dạng serde, không phải layout byte).
- `check-contract`: fingerprint tính lại ≠ bản đã commit **và** version chưa bump thì CI fail.
- Lúc khởi động, engine so `header.contract_version` và `fingerprint` với hằng số TS. Lệch thì báo lỗi rõ ràng.
- Tham khảo: `gs-wire-derive` + `contract/schema.txt` của game-stack.

### 5.5 Culling

- Làm trong **`bins/wasm` (snapshot writer)**, không làm trong `rb_sim_world`.
- Camera do main gửi qua input ring, nên luôn trễ ít nhất 1 tick. Dùng **margin** quanh frustum hoặc viewport để không bị pop ở mép màn hình.
- Culling **không** ảnh hưởng `state_hash`. Server headless không có culling.

---

## 6. Renderer adapters

```ts
// @repo/contract (generated) + @repo/engine
export interface RendererAdapter {
  init(canvas: HTMLCanvasElement, opts: RendererOptions): Promise<void>; // main thread, có DOM
  applyStatic(view: StaticView): void;
  draw(prev: FrameView, curr: FrameView, alpha: number): void;
  resize(w: number, h: number, dpr: number): void;
  onDeviceLost?(cb: () => void): void;
  dispose(): void;
}
```

> Bỏ `OffscreenCanvas` khỏi interface. Render trong worker xung đột với camera-controls, event Pixi và HUD DOM. Nếu sau này cần thì thiết kế riêng mode "render worker".

### 6.1 Template `renderer-three` (3D)

- **Import mọi thứ từ `three/webgpu`** để tránh có hai bản three trong bundle.
- **Hai đường dữ liệu**, chọn theo backend thực tế:
  - **WebGPU:** `instances` → storage buffer → TSL vertex node dựng transform và nội suy.
  - **WebGL2 fallback:** `InstancedMesh` + `InstancedBufferAttribute` (pos/rot prev+curr), nội suy trong vertex shader. **Không dùng compute/storage** trên đường này.
- `BatchedMesh` dùng matrix texture riêng, không trộn với đường storage buffer. Chỉ dùng cho static hoặc mesh đa dạng.
- Đám đông dùng VAT, chỉ vài nhân vật chính dùng `SkinnedMesh`.
- `camera-controls` (cần DOM element), picking ray lên mặt đất, sau thêm `three-mesh-bvh`.
- Mục tiêu: < 200 draw call, hiện `renderer.info` trong debug overlay.

### 6.2 Template `renderer-pixi` (2D)

- PixiJS v8 **WebGL mặc định** (từ v8.1). WebGPU vẫn experimental, chỉ bật bằng flag.
- `ParticleContainer` **không** nhận `Float32Array` thô (phải gọi `addParticle` từng object). Muốn zero-copy thì dùng **custom `Mesh` + instanced geometry** với attribute buffer đọc thẳng từ `instances`.
- Pixi không tự sort. Rust **sort sẵn theo layer** (`z` = layer key) trong snapshot writer.
- Texture atlas, culling đã làm phía Rust.

---

## 7. Input

- Một lớp abstraction cho keyboard, mouse, **gamepad** và **touch** → action map → ghi vào **input ring** (SAB, hoặc `postMessage` ở tier B).
- Camera state (vị trí, zoom, frustum) đi kèm mỗi frame để phục vụ culling.
- Rebind phím lưu ở preferences của client, không lưu trong sim.

---

## 8. Deterministic: phạm vi và luật

**Cam kết:** cùng `seed` + cùng chuỗi `Command` cho ra cùng `state_hash` **giữa native và wasm32**, trên tier A, B, D. Tier C chỉ cam kết nếu tuân thủ luật rayon bên dưới.

```toml
# crates/sim/clippy.toml: clippy lấy clippy.toml GẦN NHẤT và KHÔNG gộp với file ở root (rust-clippy #7353, kiểm tra lại),
# nên phải lặp lại các setting của root (allow-unwrap-in-tests...) trong file này
disallowed-types = [
  { path = "std::collections::HashMap", reason = "iteration order is random; use BTreeMap or slot storage (ADR-0003)" },
  { path = "std::collections::HashSet", reason = "iteration order is random; use BTreeSet or slot storage (ADR-0003)" },
  { path = "hashbrown::HashMap",        reason = "same as std HashMap (ADR-0003)" },
  { path = "ahash::AHashMap",           reason = "randomized hasher (ADR-0003)" },
]
disallowed-methods = [
  { path = "std::time::Instant::now",    reason = "wall clock; use fixed dt (ADR-0003)" },
  { path = "std::time::SystemTime::now", reason = "wall clock; use fixed dt (ADR-0003)" },
  { path = "f32::sin",    reason = "platform libm differs; use rb_sim_math::sin" },
  { path = "f32::cos",    reason = "use rb_sim_math::cos" },
  { path = "f32::sin_cos",reason = "use rb_sim_math::sin_cos" },
  { path = "f32::tan",    reason = "use rb_sim_math::tan" },
  { path = "f32::atan2",  reason = "use rb_sim_math::atan2" },
  { path = "f32::powf",   reason = "use rb_sim_math::powf" },
  { path = "f32::exp",    reason = "use rb_sim_math::exp" },
  { path = "f32::ln",     reason = "use rb_sim_math::ln" },
  { path = "f32::mul_add",reason = "FMA availability differs; use explicit a*b+c" },
]
```

> Danh sách trên viết lại theo ý tưởng của sim-game (chặn HashMap/Instant) và game-stack (chặn hàm siêu việt), không chép nguyên văn. Các phép `+ - * / sqrt` trên f32 theo IEEE là deterministic. Hàm siêu việt thì không, nên đi qua `libm`.

- `crates/game/room/clippy.toml` (riêng): cấm `Instant::now`, `thread::spawn`, `thread::sleep`. Room nhận thời gian từ shard.
- `indexmap` chỉ được dùng khi chèn theo thứ tự deterministic. Ghi điều này trong review checklist.
- **Cùng phiên bản chưa có nghĩa là cùng build** (server native và wasm32):
  - `check-sim-build`: so `cargo tree -e features` của `rb_sim_*` dưới `rb_bin_game` và dưới `rb_bin_wasm` (wasm32). Feature unification có thể khác giữa hai bin.
  - **Cấm `usize`/`isize` trong state được hash và trong wire format**, vì wasm32 là 32-bit còn native là 64-bit. Dùng `u32`/`u64`.
  - **overflow-checks** đặt giống nhau ở mọi profile build sim, hoặc dùng `wrapping_*`/`checked_*` tường minh.
  - **Chuẩn hóa NaN** trước khi đưa vào `state_hash`, vì bit pattern NaN có thể khác nhau.
- **glam:** bật `scalar-math` trong `rb_sim_*` để đường SIMD (SSE2 với simd128) không gây lệch. SIMD chỉ dùng ở renderer hoặc culling, những chỗ không vào `state_hash`.
- **Rapier:** bật `enhanced-determinism`. Feature này tương thích với `parallel` và **xung đột với `simd-*`**, nên trong sim không bật SIMD của Rapier.
- **Rayon (tier C):** chỉ dùng phép không phụ thuộc thứ tự: `par_iter_mut` ghi theo index, mỗi phần tử độc lập. **Cấm** `par_iter().sum()` hay reduce số float. Reduce thì gom về rồi cộng tuần tự.
- **Test:**
  - `determinism.rs`: chạy 2 lần cùng replay, so hash.
  - **CI native ↔ wasm:** chạy cùng replay bằng `cargo test` native và bằng wasm (Node/wasmtime), so hash.
  - Replay golden: `seed + commands theo tick` cho ra hash đã commit.
  - Server chạy cùng replay qua `rb_game_room` (có lag/jitter giả lập) vẫn ra cùng hash.

---

## 9. Build

### 9.1 Profiles (thêm vào `apps/rust-api/Cargo.toml`, không đụng `[profile.release]` của API)

```toml
[profile.wasm-release]          # client
inherits = "release"
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
overflow-checks = false         # GIỐNG game-release (mục 8)

[profile.game-release]          # server game: unwind để catch_unwind từng room
inherits = "release"
lto = "fat"
codegen-units = 1
panic = "unwind"
overflow-checks = false

[profile.profiling]             # có symbols (Chrome Performance / perf)
inherits = "game-release"
debug = true
```

### 9.2 Client wasm (stable)

```bash
RUSTFLAGS="-C target-feature=+simd128"   cargo build -p rb_bin_wasm --profile wasm-release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir ../../packages/sim-wasm ...
wasm-opt -O3 --enable-simd ...
```

> SIMD chỉ phục vụ snapshot writer và culling. `rb_sim_*` vẫn dùng scalar-math (mục 8).

### 9.3 Server game

```bash
cargo build -p rb_bin_game --profile game-release
# image: docker/game.Dockerfile → cargo chef cook -p rb_bin_game --profile game-release
```

### 9.4 Tier C: threads cho client (opt-in, tách biệt)

- Cấu hình nằm trong **thư mục build riêng** (ví dụ `apps/rust-api/wasm-threads/.cargo/config.toml`), có `target-dir` riêng. Output ra `packages/sim-wasm/threads/`.
- Cần **nightly pin cố định** (wasm-bindgen-rayon README đã test `nightly-2025-11-15`) và `-Z build-std=panic_abort,std`. `build-std` chưa có lịch stable.
- Cần đủ flag theo README của wasm-bindgen-rayon:
  - `target-feature`: `+atomics,+bulk-memory,+mutable-globals,+simd128`
  - linker: `--shared-memory`, `--max-memory=<N>`, `--import-memory`, `--export=__wasm_init_tls`, `--export=__tls_size`, `--export=__tls_align`, `--export=__tls_base`
  - `wasm-bindgen --target web`
- **Copy trực tiếp từ README** khi dựng, đừng tự gõ lại.

---

## 10. Asset, audio, save

- **Asset:** glTF → `gltf-transform` (meshopt/Draco, KTX2 qua `toktx`/Basis), atlas 2D bằng script trong `scripts/assets/`. Manifest có hash, lazy-load theo màn chơi, cache bằng Service Worker.
- **Audio:** Web Audio. Event âm thanh lấy từ channel `events`. Âm thanh không ảnh hưởng sim.
- **Save/load:** `seed + snapshot state Rust (bincode/postcard) + save_version`. Có hàm migration giữa các version, kèm test load save cũ (fixture được commit).

---

## 11. Gates và CI

| Gate | Kiểm tra |
|---|---|
| `cargo clippy -D warnings` (native **và** `--target wasm32`) | gồm luật mục 8 |
| `cargo test -p rb_sim_world -p rb_game_room` | unit + determinism + replay golden + no-alloc |
| `check-structure` (mở rộng) + `cargo tree` | luật phụ thuộc mục 3.2 |
| `check-sim-build` | feature tree của sim giống nhau dưới bin game và bin wasm |
| `cargo deny` | ép feature glam/rapier |
| native ↔ wasm hash | cùng replay, cùng hash |
| `check-contract` | fingerprint và version |
| `bench-gate` | tick time native, FPS Playwright, rooms/core từ `loadbot` không tụt quá X% so với baseline |
| Playwright smoke | load ở tier A **và** tier B, không có lỗi console |

> Giới hạn kích thước file (≈600 dòng): **thêm sau** khi codebase lớn, không bật từ ngày đầu.

---

## 12. Debug, profile, telemetry

- **Debug overlay (F3):** FPS, frame time p50/p95, tick time, tier đang chạy, draw call (`renderer.info`), số entity visible/total, latency input → snapshot, memory WASM.
- **Profile:** build `profiling` (có symbols) + Chrome Performance, bật track Worker. `performance.mark` ở đầu và cuối tick trong worker, ở đầu và cuối draw trên main. Bench native bằng `criterion`.
- **Telemetry:** lỗi fatal của worker, device lost, contract mismatch, tier thực tế, frame time p95 theo hạng máy (không gửi dữ liệu cá nhân).

---

## 13. Docs, ADR, Decision owners

**ADR khởi đầu (4), thêm khi thực sự ra quyết định:**

| ADR | Nội dung |
|---|---|
| 0001 | Sim và render tách biệt: commands in, snapshots out, culling ở bind layer |
| 0002 | Render contract: layout `#[repr(C)]`, codegen offset + fingerprint, slot index ổn định |
| 0003 | Deterministic: phạm vi cam kết, luật clippy, libm, rayon, test native ↔ wasm, cùng build |
| 0004 | Server game: process riêng, shard thread tách tokio, port/adapter, không dùng lại hub realtime web |

Các ADR sau đó (khi tới): bridge tier, renderer template, license policy, save format.

**Decision owners (`docs/architecture.md`):**

| Quyết định | Owner | Consumer |
|---|---|---|
| State, rule, physics, AI | `rb_sim_world` | `bins/wasm`, `rb_game_room` |
| Layout snapshot, version, fingerprint | `rb_sim_contract` | `@repo/contract` (generated) |
| Wire format, delta, prediction math | `rb_sim_netcode` | `rb_game_room`, `bins/wasm` |
| Vòng đời room, input timing, interest, tick log | `rb_game_room` | shard |
| Thread, tick timer, backpressure, catch_unwind | `rb_game_shard` | host |
| Socket, session, transport | `rb_game_net` | host |
| Ghép trận, cấp ticket, ghi kết quả | `modules/matchmaking` + `bins/worker` | client, `bins/game` |
| Culling, sort layer, ghi slot | `bins/wasm` | engine |
| Worker, slot ring, tier, clock, recovery | `@repo/engine` | renderer, app |
| Instance packing, shader, LOD, đường WebGPU/WebGL | `@repo/renderer` | GPU |
| Scene, camera, input map, HUD, wiring | `apps/web` | người chơi |

---

## 14. Ngân sách hiệu năng và trình duyệt

### 14.1 Theo hạng máy

| Mục | Desktop (iGPU 2022+) | Mobile mid (2023+) |
|---|---|---|
| Mục tiêu FPS | 60 | 30–60 |
| Sim tick (worker) | ≤ 10 ms | ≤ 16 ms (tick 30 Hz) |
| Main: đọc slot + upload | ≤ 1 ms | ≤ 2 ms |
| Main: render submit | ≤ 4 ms | ≤ 8 ms |
| HUD | ≤ 1 ms | ≤ 1 ms |
| **Tổng main thread** | **≤ 6 ms** | **≤ 11 ms** |
| GC trong vòng lặp nóng | 0 | 0 |
| Draw call | < 200 | < 100 |
| WASM (brotli, chưa tính physics) | < 1 MB | < 1 MB |
| Time-to-first-frame (4G) | < 3 s | < 5 s |

### 14.2 Hỗ trợ trình duyệt

| Tính năng | Chrome/Edge | Firefox | Safari |
|---|---|---|---|
| Tier A/B | ✅ | ✅ | ✅ |
| COEP `require-corp` | ✅ | ✅ | ✅ |
| COEP `credentialless` | ✅ | ✅ | ❌ (kiểm tra lại) |
| WebGPU | ✅ | đang triển khai, kiểm tra lại | đang triển khai, kiểm tra lại |
| Tier C (threads) | ✅ | ✅ | kiểm tra lại |

---

## 15. Deploy

- Header `Cross-Origin-Opener-Policy: same-origin` + `Cross-Origin-Embedder-Policy: require-corp`.
- **Hệ quả cần biết:**
  - `require-corp` chặn ads, analytics và embed bên thứ ba không gửi CORP/CORS.
  - `COOP: same-origin` làm hỏng **OAuth popup**. Login đặt ở trang ngoài game, hoặc dùng redirect thay cho popup.
  - `credentialless` không có trên Safari.
- Host tĩnh không set được header: `coi-serviceworker` (tokachi). Lần vào đầu tiên trang sẽ **reload một lần** (làm TTFF tăng). Nếu service worker bị tắt thì tự rơi về tier B.
- Brotli, `WebAssembly.instantiateStreaming`, asset nén (mục 10).

---

## 16. Game server

### 16.1 Mô hình thread

```
 clients ─TLS/WS|WT─► tokio "io" runtime (2–4 worker)
                        session task: giới hạn frame, decode, validate
                            │ input frame                  ▲ Bytes
   rtrb SPSC mỗi player ────┘ (cap 64, đầy thì bỏ cũ nhất)  │ slot latest-wins mỗi connection
                            ▼                              │ hoặc tokio mpsc(4) qua try_send
 ┌── shard thread k (pin core; số lượng = cores − io − 1) ──┴─────────────┐
 │ control: crossbeam bounded(1024) Join / Leave / Create / Drain          │
 │ loop: ngủ tới deadline room sớm nhất → với mỗi room đến hạn:            │
 │   drain input → jitter buffer → apply + tick → quantize một lần         │
 │   → delta encode cho từng client (buffer pool) → try_push               │
 │   → ghi command ĐÃ ÁP DỤNG vào tick-log ring                            │
 │ HdrHistogram thread-local (tick, encode, trễ)                           │
 └──────────────┬──────────────────────────────────────────────────────────┘
                │ crossbeam bounded(4096) Effect{LogChunk, Checkpoint, MatchEnded}
                ▼
   tokio "side" runtime (1–2 worker): effects dispatcher → port (S3, Redis, queue, metrics)
```

- Shard **không bao giờ `.await`**, không lock thứ gì dùng chung với tokio, chỉ `try_send`/`try_push`. Shard không cần được đánh thức, nó poll input ring mỗi tick.
- I/O mạng và side effect chạy ở **hai runtime riêng**, để upload S3 chậm không làm đói socket.
- **Backpressure:**

| Queue | Khi đầy |
|---|---|
| Snapshot gửi đi | Bỏ snapshot, an toàn vì delta tính theo baseline client đã xác nhận. Bỏ liên tục quá 2 s thì kick client |
| Input ring | Bỏ input cũ nhất. Client gửi lặp N input gần nhất nên tự bù |
| `LogChunk` | Room giữ lại tới một ngưỡng, quá thì đánh dấu replay không đầy đủ |
| `MatchEnded` | **Không bao giờ bỏ**, thử lại ở tick sau |

- **Tick timer:**
  - Không dùng timer tokio (chỉ chính xác tới mili giây).
  - Deadline tuyệt đối `epoch + n·dt` (không trôi). `thread::sleep` tới khoảng 200–300 µs trước deadline, sau đó `spin_loop`.
  - `PR_SET_TIMERSLACK` = 1 ns. Mặc định là 50 µs. Đặt 0 thì nó **reset về mặc định**.
  - `SCHED_FIFO` chỉ dùng khi có core độc quyền, vì có thể làm đói thread I/O.
  - Lệch pha các room trong một dt để encode và send không dồn cùng lúc.
  - Bị trễ thì chạy bù tối đa 3 tick liền, phần còn lại bỏ và ghi metric.
- **Kubernetes:** không đặt CPU limit (CFS throttling dừng cả chu kỳ). Chỉ pin thread khi dùng static CPU manager + QoS Guaranteed.
- **Panic:** `catch_unwind` cho từng room (cần profile `game-release` với `panic = "unwind"`). Một room hỏng không kéo theo cả shard.

### 16.2 Networking

- **Transport** (`rb_game_net`): trait gồm `reliable_send/recv` và `datagram_send: Option`.
  - **WebSocket binary trước.** TCP nên phía gửi bắt buộc latest-wins.
  - **WebTransport** (`wtransport` 0.7.x) sau. Safari 26.4 đã hỗ trợ nên giờ đủ trình duyệt chính, nhưng README vẫn ghi "chưa hoàn toàn production-ready". Luôn giữ WS fallback.
  - **WebRTC** (`str0m`, sans-IO) chỉ khi cần P2P hoặc NAT khó.
- **Wire format:**
  - Message điều khiển: `postcard` (format 1.0 ổn định, kiểm tra lại).
  - Snapshot: delta codec bit-packed trong `rb_sim_netcode`. Không dùng render contract, vì contract đó được thiết kế cho GPU (f32).
  - **Không dùng `bitcode` cho thứ được lưu lâu** (replay), vì format không ổn định giữa các bản major.
  - Input: cố định 8–16 byte mỗi tick, gửi lặp N input gần nhất.
- **Encode ở shard thread, sau tick:**
  - Quantize mỗi entity một lần vào history ring 32–64 tick.
  - Với từng client: interest (grid) ∩ priority accumulator trong ngân sách byte, rồi delta theo baseline client đã ack.
  - Payload giống nhau cho mọi client thì encode một lần rồi share `Bytes`.
- **Hai chế độ netcode trên cùng sim**, chọn theo thể loại:
  - **Input relay + rollback:** trận nhỏ. Server authoritative về input, chạy sim, kiểm tra `state_hash` định kỳ. Băng thông rất nhỏ, nhưng không có fog of war.
  - **State sync + interest management:** room lớn. Client chỉ dự đoán entity của mình và những gì nó chạm vào, phần còn lại nội suy.
- **Input timing:** jitter buffer cho từng player theo tick. Thiếu input thì lặp input trước. Server gửi feedback "sớm hay muộn" để client chỉnh time nhẹ.

### 16.3 Port và adapter

Trait khai báo trong `rb_game_host` (phía dùng). `Providers` chứa một `Arc<dyn Trait>` bắt buộc cho mỗi port.

| Port | Kiểu | Adapter trong `rb_game_app` |
|---|---|---|
| `JoinVerifier` | sync | Verify `rb_game_ticket` bằng Ed25519. **Private key chỉ ở `bins/api`**, node game bị chiếm cũng không tự tạo ticket được |
| `RoomDirectory` | async | `rb_infra_cache` (Redis, TTL). API ghi `game:match:<id>` (spec trận). Node gửi heartbeat `game:srv:<id>` (địa chỉ, tải, Draining) |
| `MatchResultSink` | async, at-least-once, idempotent theo `match_id` | `rb_infra_queue` (**chỉ driver Redis**) → job `matchmaking.record-result` → `bins/worker` ghi DB. API vẫn sở hữu schema |
| `ReplayStore` | async | File append-only fsync theo batch → upload qua `rb_infra_storage` (S3) |
| Metrics | pull | Mỗi giây swap histogram của shard, phục vụ Prometheus text trên admin port |

### 16.4 Crate của API: dùng lại được và cần tránh (đã kiểm tra bằng `cargo tree`)

| Dùng lại được (chỉ trong `rb_game_app` / `bins/game`) | Tránh |
|---|---|
| `rb_infra_security` (không có axum/sqlx, `TokenProvider::parse` sync. Nhưng `Claims` không có field tùy chỉnh nên game dùng ticket riêng) | `rb_kernel_config::Config` (validation production bắt buộc secret của API) |
| `rb_infra_observability` (sentry-tower/tower/hyper, không có axum) | `rb_kernel_platform` (kéo db, http, toàn bộ infra, utoipa) |
| `rb_infra_cache`, `rb_infra_storage` | `rb_kernel_db`, `rb_kernel_http` |
| `rb_kernel_core` (chỉ ở app, không bao giờ ở sim/room) | `rb_infra_events` (sqlx) |
| `rb_infra_queue` **chỉ feature Redis** | `rb_infra_queue` feature mặc định (kéo sqlx qua apalis-sql), `rb_infra_realtime` (hub JSON của web) |

### 16.5 Scale và vận hành

- **Gắn room:** mỗi room cố định trên một shard của một node, không migrate.
- **Luồng matchmaking:**
  1. `bins/api` chọn server ít tải, không đang Draining, cùng region (đọc từ directory).
  2. Ghi `MatchSpec` (roster, mode, seed).
  3. Trả `{ticket (hết hạn 30 s), wss://g-<id>.<region>/}`.
  4. Lần join hợp lệ đầu tiên tạo room.
  - Node cần địa chỉ trực tiếp ổn định (Agones là một lựa chọn, chưa kiểm tra Rust SDK).
  - **Không bao giờ gọi node game đồng bộ từ HTTP handler.** Luôn đi qua directory.
- **Drain:** nhận SIGTERM thì đặt Draining, ngừng nhận room mới, chạy tới khi các room kết thúc hoặc hết grace. Deploy blue/green, `terminationGracePeriodSeconds` ≥ trận dài nhất.
- **Crash recovery:**
  - Tick log gồm seed + checkpoint + batch command **đã áp dụng** mỗi tick (kể cả command hệ thống join/leave/timeout) + hash mỗi K tick.
  - Room dài khôi phục từ checkpoint + log, mất tối đa khoảng 1 s. Trận ngắn thì huỷ, log giữ để xử lý tranh chấp và chống cheat.
- **Observability:** histogram theo shard, lock-free. **Không log mỗi tick**, chỉ cảnh báo có rate-limit khi vượt ngân sách. Metric label theo shard, không theo room. Sentry qua `rb_infra_observability`.
- **Allocator:** jemalloc (`tikv-jemallocator`, có heap profiling), bench so với mimalloc. `#[global_allocator]` không cần unsafe trong crate của mình.

### 16.6 Ngân sách server (ước lượng, đo lại bằng `bins/loadbot`)

| Thể loại | Sim/tick | Encode/tick | I/O | Room mỗi core |
|---|---|---|---|---|
| 8 người @ 60 Hz | 0.1–0.2 ms | ~40 µs | ~960 send+recv/s | **30–60** (10–20 nếu có Rapier) |
| 100 người @ 20 Hz | 1–3 ms | 2–5 ms (tốn hơn sim) | ~4k pkt/s, ~10 Mbit/s ra | **5–7** |
| Zone MMO 2k người @ 10–20 Hz | 5–15 ms | ~60 ms nếu một thread | — | **1 zone cần 8–16 core**: encode chạy trên pool đọc frame đã quantize (double buffer), hoặc chia cell |

**Top 5 bẫy:**
1. Build của server và wasm khác nhau: feature unification, `usize`, overflow-checks, NaN (mục 8).
2. Chi phí fan-out (encode + syscall cho từng client) lớn hơn chi phí sim ở room lớn. Queue không giới hạn làm tăng latency và memory.
3. Tick bị giật do CFS throttling, dùng chung core với tokio, page fault lần đầu chạm bộ nhớ, `Vec`/`HashMap` grow trong tick.
4. Log input nhận được thay vì input đã áp dụng, làm replay chạy lệch.
5. Một room panic, hoặc mỗi room một thread. Dùng shard + `catch_unwind`.

---

## 17. Lộ trình dựng boilerplate

| Mốc | Kết quả | Tiêu chí xong |
|---|---|---|
| M0 | Group `sim`/`game` trong `apps/rust-api`, profiles, `check-structure` mở rộng, `apps/web`, `gates:game`/`gates:web` | gates xanh, `cargo check --target wasm32` cho sim |
| M1 | `rb_sim_contract` + **codegen offset/fingerprint** + `rb_sim_world` 50k entity + determinism + no-alloc test + bench | `cargo test`, contract sinh ra TS |
| M2 | `bins/wasm` → `@repo/sim-wasm`, engine **tier A + slot ring 4 slot + seq**, template three (WebGL2 instanced) | 50k entity ≥ 60 FPS desktop, không tear |
| M3 | Tier B + tier D, nội suy theo `sim_time`, tab hidden | Playwright pass ở A và B |
| M4 | Test native ↔ wasm hash, `check-sim-build`, replay golden, `bench-gate` | CI đủ gate |
| M5 | `rb_sim_netcode` + `rb_game_{ticket,room,shard,net,host,app}` + `bins/game` (WS binary) + module matchmaking | 2 client chơi cùng room qua ticket |
| M6 | Prediction/reconciliation ở client, jitter buffer, delta + interest, `bins/loadbot` | đạt ngân sách 16.6 cho thể loại mục tiêu |
| M7 | Tick log + checkpoint + `ReplayStore`, drain, `MatchResultSink` → worker ghi DB, metrics | kill node → room dài khôi phục; deploy không rớt trận |
| M8 | Đường WebGPU (TSL), prev trên GPU, culling + margin | main ≤ 2 ms/frame ở 50k (desktop) |
| M9 | Template pixi, input abstraction, debug overlay, recovery client | demo 2D cùng sim |
| M10 | Asset pipeline, save/load + migration, `pnpm gen system <name>` | scaffold module mới không sửa wiring tay |
| M11 (opt-in) | WebTransport, tier C threads + rayon, Rapier `enhanced-determinism` | hash vẫn khớp; WT có fallback WS |

---

## 18. Repo tham khảo

> Đều là dự án cá nhân, 0–326 sao, chủ yếu từ năm 2026. Đọc để lấy pattern, **không fork, không chép code**.

| Repo | License | Lấy gì | Tránh gì |
|---|---|---|---|
| [isaaclyon/sim-game](https://github.com/isaaclyon/sim-game) | **Không có LICENSE** (mặc định giữ toàn quyền) | `crates/sim` thuần + `crates/sim-wasm`; ADR "commands in, snapshots out"; ý tưởng clippy chặn HashMap/Instant; nội suy giữa 2 snapshot; ẩn bằng cờ thay vì nén mảng; 50k xe ≈165 fps với 1 draw call | Chép nguyên văn file; CPU ghi ma trận là chi phí chính mỗi frame (họ tự ghi nhận) |
| [bendgk/game-stack](https://github.com/bendgk/game-stack) | xem LICENSE | Server và client dùng chung crate; prediction/rollback; **clippy chặn hàm siêu việt + libm**; `gs-wire-derive` + `contract/schema.txt`; zero-copy `memory.buffer`; HUD ~15 Hz | Gần như không có test TS; R3F; WebRTC chỉ LAN |
| [galeon-engine/galeon](https://github.com/galeon-engine/galeon) | **AGPL + thương mại** | `FramePacket` trung lập, `RENDER_CONTRACT_VERSION` ở cả hai phía; package `render-core`/`three`/`r3f` | **Chỉ học ý tưởng** |
| [Sidem/HexFactory](https://github.com/Sidem/HexFactory) | xem LICENSE | Frontend chia `app/` `core/` `rendering/three` `input/` `ui/`; snapshot có kiểm tra revision; `BENCHMARKS.md` | File Rust ~2.5k dòng (`balance.rs`), TS ~1.9k |
| [gianlucamazza/satelliteinc](https://github.com/gianlucamazza/satelliteinc) | xem LICENSE | Layout gọn `crates/core` / `crates/wasm` / `web/{render,sim,ui}`; `content/` cho data; `deny.toml` | `sim.rs` 2.5k dòng, `panel.ts` 1.6k dòng |
| [tokachi269/wasm-boids](https://github.com/tokachi269/wasm-boids) | xem LICENSE | Bảng Decision owners + invariants; benchmark baseline; `coi-serviceworker` | `App.vue` 3.8k dòng; C++ / Vue / webpack |
| [katanabe/wasm-3d-playground](https://github.com/katanabe/wasm-3d-playground) | **Không có LICENSE** | So sánh song song bản JS và bản WASM của từng thuật toán | Trả về `Vec<f32>` nên bị copy, không có worker |
| [RReverser/wasm-bindgen-rayon](https://github.com/RReverser/wasm-bindgen-rayon) | Apache-2.0 | **Nguồn chuẩn cho flag build tier C**, feature detect, build 2 bản (có thread và không) | Demo dùng webpack |

### Tài liệu nền
- [web.dev: Using WebAssembly threads from C, C++ and Rust](https://web.dev/articles/webassembly-threads)
- [Tweag: Threads and messages with Rust and WebAssembly](https://www.tweag.io/blog/2022-11-24-wasm-threads-and-messages/)
- [wasm-bindgen issue #3298: SAB làm WASM memory](https://github.com/wasm-bindgen/wasm-bindgen/issues/3298)
- [16 Patterns for Crossing the WebAssembly Boundary](https://dev.to/rafacalderon/16-patterns-for-crossing-the-webassembly-boundary-and-the-one-that-wants-to-kill-them-all-5kb)
- [Rapier: determinism](https://rapier.rs/docs/user_guides/rust/determinism/)
- [PixiJS: renderers](https://pixijs.com/8.x/guides/components/renderers) · [ParticleContainer](https://pixijs.com/8.x/guides/components/scene-objects/particle-container)
- [three.js: WebGPURenderer manual](https://threejs.org/manual/pages/webgpurenderer.html) · [forum: TSL và WebGL2](https://discourse.threejs.org/t/tsl-and-webgl2-vs-webgpu/87974)
- [Rust project goal 2026: build-std](https://rust-lang.github.io/rust-project-goals/2026/build-std.html)
- [caniuse: COEP credentialless](https://caniuse.com/mdn-http_headers_cross-origin-embedder-policy_credentialless)

---

## 19. Câu hỏi mở

1. ECS: tự viết SoA (kiểm soát layout tuyệt đối) hay `hecs` (nhanh làm)?
2. Thể loại game mục tiêu đầu tiên (8 người @ 60 Hz, 100 người @ 20 Hz, hay zone MMO)? Quyết định chế độ netcode (relay + rollback, hay state sync + interest).
3. UI overlay: Svelte, Solid hay vanilla?
4. Kênh phân phối chính: web riêng (tier A) hay portal/iframe (tier B là chính)?
5. Hạng máy client thấp nhất: mobile ngay từ M2, hay để sau?
6. Hạ tầng server game: Kubernetes (+ Agones?) hay VM/bare metal? Cần nhiều region ngay không?

---

## Changelog

**v4 (2026-11-27), gộp vào rust-api + kiến trúc server (đề xuất của Opus 5.5):**
- Bỏ workspace `apps/sim`. Sim thành group `crates/sim/` (`rb_sim_*`) trong `apps/rust-api`: một Cargo.lock cho API, server game và wasm. Không đặt trong `kernel/`.
- Thêm group `crates/game/` (`rb_game_{ticket,room,shard,net,host,app}`) và `bins/{game,wasm,loadbot}`. Meta-game là `modules/{matchmaking,leaderboard,match_history}`.
- **Bỏ ngoại lệ unsafe:** giữ `forbid`, JS tạo view từ `ptr/len`.
- Thêm profile `wasm-release` (abort) và `game-release` (unwind), giữ nguyên `[profile.release]` của API.
- `@repo/sim-wasm` là package generated cho output wasm. Turbo task `build:wasm`.
- Deterministic: so feature tree, cấm `usize`, overflow-checks thống nhất, chuẩn hóa NaN. clippy.toml không gộp với root.
- Luật phụ thuộc theo từng crate + cách ép (check-structure, cargo tree, cargo-deny features, test no-alloc).
- Mục 16 mới: thread model, backpressure, tick timer, networking, port/adapter, danh sách crate API dùng lại được/cần tránh, scale/drain/recovery, ngân sách server, top 5 bẫy.
- Dockerfile riêng, clippy wasm32, gate tách theo đường dẫn. Lộ trình và câu hỏi mở cập nhật.

**v3 (2026-11-27):**
- Đặt tên theo vai trò: bỏ prefix `game-`/`gm_`. `apps/sim` (Rust workspace), `apps/web`, `@repo/{contract,engine,renderer}`, `templates/renderer-*`, `check-deps`/`check-contract`, `gates:sim`/`gates:web`. Chỉ giữ `game` ở `pnpm gen game`.
- Server chuyển từ app riêng thành `bins/server` trong cùng workspace với `sim`, cạnh `bins/wasm`. Thêm mục 3.1 so sánh thư viện `sim` với hai bin.
- `clippy.toml` deterministic đặt ở `crates/kernel/` và `crates/sim/`, không áp cho bins.


**v2 (2026-11-27), sửa theo review của Opus 5.5:**
- **Critical:**
  - Flag build threads đầy đủ, tách riêng thành tier C opt-in (C1).
  - Triple buffer → **slot ring 4 slot + held mask + seq** (C2).
  - `instances` dùng **slot index ổn định + generation** (C3).
  - Codegen offset bằng **derive tự viết + fingerprint**, ts-rs chỉ cho type (C4).
  - Deterministic: chặn hàm siêu việt, libm, glam scalar-math, Rapier `enhanced-determinism`, luật rayon, test native ↔ wasm (C5).
  - Sửa số ADR (C6).
- **Major:**
  - Layout theo convention repo: Cargo workspace trong `apps/`, crate `gm_*`, ngoại lệ unsafe/generated/chiều codegen ghi rõ, `pnpm generate`/`gen`/`gates:game` (M1).
  - Culling chuyển sang bind layer (M2).
  - `sim_time` + render trễ 1 tick (M3).
  - Quy tắc bộ nhớ (M4).
  - Ghi rõ tier B có copy (M5).
  - **Mặc định stable Rust + memcpy vào SAB** (M6).
  - Pixi WebGL mặc định + custom instanced Mesh (M7).
  - Three hai đường WebGPU/WebGL2, import `three/webgpu` (M8).
  - Bỏ `OffscreenCanvas` (M9).
  - Hệ quả COOP/COEP (M10).
  - Codegen đưa lên M1, ngân sách theo hạng máy nhất quán (M11).
- **Minor:**
  - Ghi chú license (không chép clippy).
  - Sửa mô tả sim-game/HexFactory.
  - View f32 + u32.
  - clippy chỉ áp cho game workspace.
  - Giảm xuống 3 ADR, gate giới hạn file để sau.
- **Bổ sung:** chọn renderer lúc scaffold (template), input abstraction, recovery, asset/audio/save, debug overlay, profile, telemetry, ma trận trình duyệt.
