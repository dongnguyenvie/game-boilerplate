# Decisions

## Redis queue cleanup (finished and dead jobs)

- **Rule: every key the app writes to Redis under `REDIS_KEY_PREFIX` has a lifetime**: a TTL, or a cap that a
  consumer drains. A new key without one is refused in review, and `docs/deploy.md` *Redis keys and their
  lifetime* lists every pattern. (This repository has no numbered engineering spec; this entry is the rule.)
- **apalis-redis 0.7.4 never deletes a finished job.** `done_job.lua` and `kill_job.lua` leave the payload in the
  job data hash (`<prefix>queue:jobs:data`), the result in `<hash>::result` and the id in the done or dead sorted
  set, with no TTL, and the app never called `vacuum()` (which ignores `::result` and the dead set anyway). On a
  shared Redis these grew without bound.
- **The Redis queue driver cleans them itself** (`rb_infra_queue`, `drivers/redis.rs`), on the processes that run
  the workers: at start and at each boundary of `QUEUE_REDIS_CLEANUP_INTERVAL_S` (default 3600, 0 = off) the one
  process that wins the tick claim removes the done jobs older than `QUEUE_DONE_RETENTION_S` (default 86400) and
  the dead jobs older than `QUEUE_DEAD_RETENTION_DAYS` (default 7), by their score in the set, from the set, the
  data hash and `::result`. It works in batches of `QUEUE_REDIS_CLEANUP_BATCH` (default 500, 1..=1000): one Lua
  script per batch (`ZRANGEBYSCORE ... LIMIT`), never `KEYS` or an unbounded `ZRANGE`. Key names come from the
  apalis-redis `Config` of the one job namespace `<prefix>queue:jobs`. One `info` line per run; the last run is in
  `<prefix>queue:cleanup:last` (7 days). Waiting, delayed and running jobs are never touched. The postgres and
  memory drivers have no such cleanup.
- **`Queue::stats()`** returns the set and hash sizes and the last run (`None` unless the driver is redis). No admin
  card shows it yet.
- **No env change is needed to deploy it:** all four variables are optional and their defaults are the values above.
  The first pass after a deploy drains the old backlog at once.

## Checks and conventions (README and check review)

- **`apps/desktop/src-tauri` now has a `rust-toolchain.toml` with the same Rust pin** as `apps/rust-api`, and
  edition 2024 like the rest of the Rust code. This reverses the entry below that left it on the default toolchain:
  the newest stable (1.100) had a clippy lint (`useless_conversion` in `src/lib.rs`) that the pin did not, and
  nothing ran clippy there. A raise of the pin changes both files.
- **`pnpm check` runs the checks it had left out:** fmt and clippy of `src-tauri` (`fmt-desktop`,
  `clippy-desktop`), clippy of `rb_bin_game` with `agent-debug` (until now a step to remember), `tsc` of
  `apps/web/e2e`, and the rust-api Node tools `check:migrations`, `check:schema-names` and `check:user-data`.
  `tsconfig.parity.json` stays in `gates:web`: it needs the wasm build. A warm run of all 24 steps took 9.8 s (M4).
- **`check:migrations` compared with `origin/master`,** a branch this repository does not have, so the check for
  an edited published migration always skipped with a warning. It now uses `origin/main`, or
  `MIGRATIONS_BASE_REF` (a fork sets `upstream/main`).
- **npm versions: what ships is pinned exactly, tools take `^`.** The renderers and Capacitor already did this.
  The desktop shell had `^` on `@tauri-apps/api` and `@tauri-apps/plugin-store`, which must match the Rust crates
  (`tauri-plugin-store =2.5.1`); they and `@tauri-apps/cli` are now exact. Every `vite` specifier is `^7.3.8`,
  the version the lock file already held.
- **The Capacitor template's Android tests are removed.** `ExampleInstrumentedTest` asserted the package name
  `com.getcapacitor.app`, not the app's, so it failed on any device; `ExampleUnitTest` tested `2 + 2`. The
  Gradle test dependencies stay for a game's own tests.

## Agent debug API (`window.__agent`, `pnpm debug`)

- **Gated at build time, not at run time.** The module is in dev builds and in builds with `VITE_AGENT_DEBUG=1`,
  and nowhere else: a production bundle has neither the code nor a switch to turn it on. A query parameter would
  have shipped it to players. `scripts/build-pages.sh` refuses the variable and checks `apps/web/dist` for
  `__agent` afterwards, since an `apps/web/.env.local` would also set it.
- **Separate from `?debug`.** The Playwright tests read `window.__game` on production builds, and `?debug` also
  turns on renderer counters that change the numbers being measured. `__agent` changes nothing in the frame.
- **It wraps `console`** (error, warn, info, log) to keep a ring of the last 1000 entries. DevTools then shows the
  wrapper as the caller of every log line in dev builds; the stack in the message is unchanged.
- **Input goes through `ActionState`** (move, aim direction, fire), the same path as the touch sticks, so it works
  in every tier and online.
- **The game server half is a Cargo feature** (`agent-debug` on `rb_game_app`, forwarded by `rb_bin_game`), so the
  production image (`game.Dockerfile` builds without it) has no ring and no `/debug` routes, and a feature build
  refuses `GAME_ENV=production`. The routes sit on the existing admin port, which is bound to loopback or the
  internal network, not on the public ws port. The host crate only knows a `DebugLogs` trait; the ring is a
  `tracing` layer in `rb_infra_observability`. It allocates per log event, which is fine: only the io and side
  runtimes log, never a shard thread.
- **Match ids are logged as hex** (`Display` of `MatchId`, the uuid without dashes) instead of a byte array, so an
  agent can grep or `q=` for the id the page has.
- `pnpm debug game` serves on 7100/7102, not 7000: macOS's AirPlay receiver holds 7000.
- Not built yet: a trace id from the page through the API (needs the API's log ring too).

## `apps/desktop`: CSP, exact pins, Rust toolchain

- **The desktop shell sets a CSP** (`tauri.conf.json`; it was `null`). Scripts, styles, workers and images load
  only from the app itself (`blob:` for workers and images, `data:` for images), so a page that ends up running
  injected markup still cannot pull in remote code. It allows less than a browser tab of the same build would.
  - `'unsafe-eval'` stays in `script-src`: PixiJS 8 generates its uniform upload code with `new Function` and
    throws without it. `pixi.js/unsafe-eval` would replace that code in the 2D renderer's per-frame path, and its
    cost has not been measured. `'wasm-unsafe-eval'` is for the sim.
  - `connect-src` allows any `https:` and `wss:` host and plain `http`/`ws` on `localhost` and `127.0.0.1`. The
    API comes from `VITE_API_URL` (or port 7001 on the page's host) and the game server from the match ticket's
    `serverUrl`, so neither is known when the shell is built. A deploy that wants one host lists it there.
  - `dangerousDisableAssetCspModification: ["style-src"]`: Tauri would otherwise add a nonce to `style-src` for
    `index.html`'s inline `<style>`, which turns `'unsafe-inline'` off, and the HUD sets inline styles.
  - `devCsp` is the same policy: the dev server's HMR socket (`ws://127.0.0.1:1420`) is already in `connect-src`.
- **`src-tauri` pins each dependency exactly** (`=x.y.z`, the versions its `Cargo.lock` held), as the rest of the
  repository does, and no longer lists `serde` / `serde_json`, which its code did not use. The version comes from
  `apps/desktop/package.json`.
- **`apps/rust-api/rust-toolchain.toml` pins Rust 1.99.1** with the `wasm32-unknown-unknown` target, the version
  the Dockerfiles and `scripts/build-pages.sh` already pinned. With `channel = "stable"`, a fresh checkout on the
  newest stable failed `pnpm check` (clippy) until `RUSTUP_TOOLCHAIN` was set by hand. `src-tauri` is outside that
  directory and keeps the default toolchain.
- **Correction:** the entry below says a window without focus pauses the game. No game code reads
  `platform.lifecycle` yet: the engine pauses on its own `visibilitychange` listener, which a window that only lost
  focus does not fire. The adapter's focus rule applies once code reads it, and an online match must not pause on
  it ([spec](specs/multiplatform.md#what-stays-on-the-dom)).

## `apps/desktop`: Tauri 2 around the web build

- **The shell serves the web app's own production build** (`apps/web/dist`) and adds one file to it: the adapter's
  bundle, as a module script ahead of the game's. Nothing of the game is built or configured a second time, so a
  change to `apps/web`'s Vite config or output reaches the desktop build unchanged.
- **Dev runs the web app's dev server**, from `apps/desktop/vite.config.ts` (the web config merged with a plugin
  that adds the same script), so HMR and the COOP/COEP headers are the web app's.
- **`src-tauri` is a Cargo workspace of its own**, not a member of `apps/rust-api`: that workspace's rules (one
  exact pin per dependency, the crate structure check, its lock file in the Dockerfiles) are for the server and
  the sim, and do not fit a GUI dependency tree. `pnpm check` does not cover it; `pnpm --filter desktop build`
  compiles it.
- **Storage is the Tauri store plugin** (`platform.json`, a JSON file in the app config directory) rather than
  a file the shell reads and writes itself: the plugin has the permissions, the atomic write and the path.
- **A window without focus counts as not visible, and pauses the game.** A browser tab is hidden when left; a
  desktop window only loses focus. The engine already released the sticks on `blur`.
## `apps/desktop`: Tauri 2 around the web build

- **The shell serves the web app's own production build** (`apps/web/dist`) and adds one file to it: the adapter's
  bundle, as a module script ahead of the game's. Nothing of the game is built or configured a second time, so a
  change to `apps/web`'s Vite config or output reaches the desktop build unchanged.
- **Dev runs the web app's dev server**, from `apps/desktop/vite.config.ts` (the web config merged with a plugin
  that adds the same script), so HMR and the COOP/COEP headers are the web app's.
- **`src-tauri` is a Cargo workspace of its own**, not a member of `apps/rust-api`: that workspace's rules (one
  exact pin per dependency, the crate structure check, its lock file in the Dockerfiles) are for the server and
  the sim, and do not fit a GUI dependency tree. `pnpm check` does not cover it; `pnpm --filter desktop build`
  compiles it.
- **Storage is the Tauri store plugin** (`platform.json`, a JSON file in the app config directory) rather than
  a file the shell reads and writes itself: the plugin has the permissions, the atomic write and the path.
- **A window without focus counts as not visible, and pauses the game.** A browser tab is hidden when left; a
  desktop window only loses focus. The engine already released the sticks on `blur`.

## `@repo/platform`: one interface for web, Tauri and Capacitor

- **Adapters register at runtime** (`registerPlatform`) instead of the web app importing them, so a shell adds one
  without editing game code. The registry is on `globalThis`, which also covers an adapter bundled on its own.
  Registering after `detect()` throws: a silently ignored adapter would be harder to find.
- **Storage is async** because native stores are. The web app's sign-in store became async with it. A write that
  `localStorage` refuses is now kept in memory for the run (before, it was dropped).
- **The engine keeps its own DOM listeners** (visibility, blur, input). They work in both web views, and routing them
  through the platform would change the engine's API for no gain today.
- **Vitest** runs the package's unit tests (`pnpm --filter @repo/platform test`, part of `pnpm gates:web`). They use
  plain fake browser objects, no DOM library.

## No owner-specific deploy values in the tree

- **`GHCR_OWNER` has no default.** Both production compose files require it (`${GHCR_OWNER:?…}`), so a deploy sets
  it in its environment. A missing value stops compose instead of pulling someone else's images.
- Domains, hosts and storage endpoints in docs and example files are placeholders (`*.example.com`) or localhost.
- The comments in the three applied migrations are left as they were: sqlx checksums each file, so any edit would
  fail `migrate` on a database that has run them.

Deviations from `docs/web-game-boilerplate.md` and choices the spec leaves open, newest first.

## Join latency: fill wait, long poll, lobby preload

- **Where the time went** (from the code, with the production drivers): a solo `arena8` player waited `max_wait` 3 s;
  then for the next 1 s cron tick (0–1 s); then, with `QUEUE_DRIVER=redis`, for the queue worker to pick the job up
  (apalis-redis polls every 1 s, 0–1 s); then for the client's next 500 ms poll (0–500 ms, plus a round trip). The
  inline `form_matches` of the enqueue never helps a solo player, because nothing has waited yet.
- **Fill wait.** `Mode.max_wait` is gone. A mode that fills with bots waits `MATCHMAKING_FILL_WAIT_MS` (default
  1000, 0 allowed) from the oldest queued request; a human-only mode forms as soon as `min_players` are queued. The
  trade-off: players who queue more than about a second apart now get separate rooms. Raise the variable to bring
  back a longer window.
- **Long poll, not SSE or a WebSocket.** `GET /v1/matchmaking/requests/{id}?waitMs=` holds a queued request for up
  to 5 s (`MAX_POLL_WAIT`, well under `REQUEST_TIMEOUT_MS` and the shutdown budget). It is the same operation, auth
  header and response, so no new contract surface: `EventSource` cannot send the bearer header, and a socket would
  need its own auth. Version skew is handled in both directions (by design; neither pairing was run): without
  `waitMs` the API answers at once, and the web client keeps its status requests at least 500 ms apart, which is about
  the old poll against an API that ignores the parameter.
- **The held request forms the match.** When its fill wait ends it runs `form_matches` itself (a transaction with
  `FOR UPDATE SKIP LOCKED`, so replicas and the cron job may race it safely). No new timer task, and the match no
  longer depends on the cron tick or the queue poll. The cron job stays for clients that do not hold a request, and
  for expiry.
- **Wake-up is in-process:** a broadcast of the request ids that were matched or cancelled. A match formed by
  another API replica is seen at the next recheck (500 ms, `POLL_RECHECK`). Redis pub/sub was not wired for this:
  a replica's own held request forms the queue when its fill wait ends, so the recheck matters only for players who
  share a match formed elsewhere.
- **`created_at` comes from the application clock** (it was the database's `now()`), because the same clock
  measures the fill wait; with a 1 s wait, skew between the two hosts would show.
- **Lobby preload:** an `?online` page loads the renderer chunk and the sim wasm while the player is in the lobby
  (`preloadSim` in `@repo/engine`; assets are immutable), so those downloads are not between the ticket and the
  socket. The sim worker script is still fetched at boot.
- **No netcode change.** The room, `Hello`/`Welcome` and `NET_PROTO_VERSION` are untouched. `packages/contract` is
  the sim ↔ renderer layout only and holds no API types, so it did not change; the web's request types are in
  `apps/web/src/features/match/match-api.ts`.
- **Timings in the logs:** `match formed` has `waited_ms`, `pick_us` (game server status), `spec_us` (match spec
  write) and `form_us`; debug lines give the ticket's `sign_us` (API) and the join's `route_us` and `admit_us`
  (game node).

## Front-end runtime performance pass

- **three is patched** (`patches/three@0.187.0.patch`, `pnpm patch`). Most of what a 3D frame allocated (the total
  fell by 77–89 %) came from a few lines in three r187 that allocate for no result: a closure that made `Attributes.update` create a
  context on every call, string keys built per draw and per pass, `array.length = 0` and `Set.clear()` freeing
  storage that the next frame allocated again, a new state object per WebGPU pass, hashes recomputed from
  unchanged numbers, a frustum built although nothing is culled, and `for…of` in the per-object loops. No option
  turns these off. Each hunk keeps three's behaviour and is marked `[patch]`; patched and unpatched builds drew
  pixel-identical frames (docs/performance.md). **Cost:** the patch is tied to the exact pin. When three moves,
  redo it or drop it and measure again (`heap.spec.ts` fails if the allocations come back). `pnpm gen renderer
  --keep 2d` removes it with the renderer. Rejected: writing our own WebGL2/WebGPU renderer (0 bytes of ours,
  but it drops three, which the spec names), and overriding three's private methods at run time (breaks
  silently).
- **What is not zero is explained, not hidden** (docs/performance.md, "What is left"): GPU API wrapper objects, one
  GPU fence per frame (`gpu-queue.ts`, which prevents the uncapped 0.8 s stalls), one view per WebSocket message,
  and numbers V8 boxes. Removing the fence or marking only every nth draw would change the stall bound, so it stays.
- **3D backend: WebKit starts on WebGL2, and WebGPU must pass a test frame.** On an iPhone (iOS 26, Chrome, so
  WebKit) the 3D view showed only the clear colour while the match ran. The cause is **not confirmed**: Playwright's
  WebKit on this macOS has no `navigator.gpu`, and no device was at hand. So WebKit (detected by
  `navigator.vendor`, which every iOS browser reports as Apple) gets WebGL2, which draws the scene in Playwright
  WebKit; `?backend=webgpu` still asks for WebGPU. Whenever WebGPU is about to be used, a test frame is drawn on a
  scratch canvas first (a canvas that had a `webgpu` context cannot give a `webgl2` one) and checked for GPU errors
  and for a blank picture; failure falls back to WebGL2 with a console warning. The test costs start-up time on
  WebGPU browsers (docs/performance.md, startup).
- **Touch mode caps the canvas at 1920 × 1080 pixels** on top of the DPR cap of 2. A flat 2 let a 1366 × 1024
  tablet draw 5.6 MP. Under the budget a phone stays at DPR 2 (844 × 390) or nearly (932 × 430: 1.97); that tablet
  gets about 1.22. It is a pixel budget, not a lower DPR, so phones lose no sharpness. `?dpr=` overrides it for
  comparing on a device. Desktop is unchanged. **Not measured:** any phone or tablet GPU.
- **The sim and the renderer start side by side** (`createEngine` accepts a promise of the renderer): before, the
  renderer chunk, then the worker and wasm, then the GPU set-up ran one after another. A failure on either side
  disposes the other. This moves when the sim's first tick falls relative to the display's frames, which showed
  up in `perf.spec` as a steady tier B 2D difference; it is the start offset, not the code (docs/performance.md,
  "Two upload speeds"). Running only `init` after the sim did not change it and cost about 100 ms of first-frame
  time on a slow link in 2D, so it was not kept.
- **Net panel:** under the scoreboard on every screen size (the two overlapped on desktop); styles in `hud.css`.
  Its graph still samples at 4 Hz and is redrawn at 1 Hz, because each redraw of this rarely run code allocated
  about 10 KB.

## Browser tests (T7, T8)

- **Playwright in `apps/web/e2e`**, on the installed Google Chrome: `test:e2e` (smoke + real hidden tab),
  `test:perf` (frames, heap, wasm timing). Both need a build first and are not part of `pnpm check`; no workflow
  runs them. `pnpm --filter web check-types` type-checks them. Numbers: `docs/performance.md`.
- **A really hidden tab needs raw CDP:** Playwright reports every page it controls as visible, so
  `hidden.spec.ts` starts its own Chrome. The per-tier smoke check overrides `document.hidden`.
- **`?zoom=` (4..400, default 28):** 220 shows the whole arena, so all 50k entities can be measured on screen.
- **`?debug` also measures:** `EngineOptions.profile` emits `frame:acquire|app|draw|total` marks and counts
  `EnginePerf.tornDraws` (a held slot that changed during `draw`); `window.__game.read()` exposes the numbers.
  Both allocate, so the heap test runs without `?debug`.
- **Fixed (M3 had never run tiers B and D in a browser; they run now):** a page opened in a hidden tab kept
  ticking; the first frame after a return could get a wrong or negative `frameMs`; a worker failure during
  renderer start-up was dropped; `percentiles` allocated every 30 frames after warm-up; `InstancedRange.subsOf`
  allocated an iterator per upload and `SlotRingWriter.commit` a subarray per tick; the debug HUD clamped
  tick µs to 9999; every load logged a favicon 404.
- **Budgets missed, accepted for now:** 0 allocations per frame (mostly inside three.js and PixiJS) and, in
  some runs, 2D instance upload ≤ 1 ms. The frame totals are well inside 6 ms. Spec budgets left as they are.

## Netcode polish (M6: prediction, jitter buffer, lead feedback, C14, session resume)

Scope narrowed by the coordinator: delta/interest/state sync (C11/C12) and `bins/loadbot` (C13) are another task.
Prediction/reconciliation, the per-player jitter buffer and lead feedback were already in M5; this pass fixes them
and adds the M5 gaps (C14 smoothing, session resume).

- **Jitter ring bound (fix):** an input for `last + 1 + 64` shared its ring index with `last + 1` and could overwrite
  it before the room took it. Inputs more than 64 ticks ahead (`ft > last + 64`) now count as early and are dropped.
- **`inputs_late` counts the newest frame only:** older redundant copies in a packet are always behind the room;
  counting them made the metric useless. A late *newest* frame is what says the client's lead is too small.
- **Server-initiated state while Running (fix):** when a relay range leaves the applied ring (slow socket, resume
  out of range) the room sends a full state without a Welcome; the client used to reject those chunks. It now
  treats a chunk at offset 0 in Running as a resync (`stats.resyncs` + 1, local clock kept).
- **Session resume without a proto bump:** `Welcome.state_len = 0` means "no state, relay from `state_tick + 1`";
  the server only sends it to a `Hello` with `resume_tick`, which older clients never set. `JoinRequest` gained
  `resume_tick`; `Player.resume_from` holds it until the Welcome is out. The client sends `resume_tick` only while
  its confirmed state is good (not after a resync request), and checks `state_tick == confirmed_tick` and the slot.
- **Relay catch-up frames:** `send_relay` sends up to 4 frames of `MAX_FRAME_TICKS` per tick (was one frame, more →
  full state), so a resume up to 56 ticks old and a briefly full outbox recover without a state transfer.
- **Resume catch-up:** `start_running` counts the initial catch-up from the predicted tick (already past
  `state_tick` on a resume), not from `state_tick`.
- **C14 smoothing in `bins/wasm/src/smooth.rs`:** around each message, the drawn position of every remote avatar is
  kept; after a rollback the correction becomes a render offset decaying with τ = 33 ms (≈ 5 % left after 100 ms),
  added to the pose block after `SnapshotWriter::write`. Own avatar, respawns (generation change), teleports, dead
  avatars and corrections > 4 world units snap. A resync clears all offsets.
- **Reconnect UX:** `Engine.netReconnect(url, ticket)` (all tiers) reconnects in place; the overlay shows a banner
  ("reconnecting (n/4)…", "connection lost", "disconnected") and a 30 s graph of RTT, lead and rollback ticks per
  4 Hz sample (canvas 2D, fixed Float32Array rings).
- **Not done here (later tickets):** T3/T8 tests for the fixes above, a manual two-browser resume check (no
  browser and server pair in this run).

## Game server, matchmaking and online client (M5)

Server crates (`docs/specs/server.md` fixed in the same PR where an API differs):

- **`Room::new` returns `Result<Room, WorldError>`:** `World::new` can fail on a bad mode config; the shard maps
  the error to a failed adoption instead of panicking.
- **`Room::join` returns the request on error** (`Err((RoomJoinError, JoinRequest))`), so the shard can hand the
  rings back in `Effect::JoinFailed` without a clone.
- **`SessionParts` carries `session`:** the host needs the id to close the right connection.
- **`Effect::Stopped { shard }`:** the shard thread reports that it left its loop, so shutdown can wait on it.
- **Effects are boxed in the host pump** (`Effect(Box<Effect>)`): `Effect` holds a `Box<Room>` path and is large.
- **`JoinFailed` mapping:** `NotInRoster` and `BadSlot` become `Reject{BadTicket}` (a valid ticket for a slot the
  room does not know is a bad ticket from the client's point of view).
- **Shutdown uses a `watch::Receiver<bool>`** passed to `serve` and `run`; there is no `HostHandle`.
- **`ModeSpec` has no `quant` field:** `QuantConfig` belongs to the state-sync codec (C11), not the room table.
- **`NetStats` is not in the render-contract registry:** it is a wasm-local view (`Layout` derive), read by a
  hand-written TS reader (`packages/engine/src/net/net-types.ts`) until contract_gen emits it.
- **`ClientConfig::default()`** uses `online_world` and `max_predict_cap 16`.
- **A StateSync room still publishes relay frames** (C12 replaces that path); `Room::step` ignores `now_us` until
  then (time comes in the packets).
- **Game config without figment:** `rb_game_app::config` reads `GAME_*` env by hand (a dozen keys; figment would
  pull JSON/TOML crates into the game side). `GAME_REDIS_URL`/`GAME_REDIS_KEY_PREFIX` fall back to the API's
  `REDIS_URL`/`REDIS_KEY_PREFIX`.
- **Dockerfile path:** `apps/rust-api/docker/game.Dockerfile`, next to the API's docker files.
- **`GAME_ADMIN_BIND` is `127.0.0.1:7002` in `.env.example`:** the default 7001 clashes with the API's HTTP port
  when both run on one machine.

Matchmaking (`rb_mod_matchmaking`):

- **JSON is camelCase** like the rest of the API (`requestId`, `serverUrl`, `ticketExpiresAt`); the spec table
  names fields in snake_case.
- **`slot` in the ticket body** (poll and rejoin): the client needs its player index for camera and HUD before
  `Welcome`.
- **`matchmaking_matches.server_url`:** stored at match time, so poll and rejoin answer without a directory read.
- **No FK from `matchmaking_requests.user_id` to `users`:** the repo has no cross-module FKs; the table is in the
  users registry as `Keep`. An extra partial index on `match_id` serves rejoin and `slot_in`.
- **Migration name** `matchmaking_queues` (check-migrations needs `<module>_<what>`).
- **`DEFAULT_REGION = "local"`**, region `[a-z0-9-]{1,32}`.
- **New error codes** `ALREADY_QUEUED`, `UNKNOWN_MODE`, `NOT_QUEUED`, `MATCH_NOT_LIVE`.
- **Dev signing seed:** without `MATCHMAKING_TICKET_KEY` the module signs with a fixed dev seed (its public key is
  the `GAME_TICKET_KEYS` value in `.env.example`); production refuses to boot without the key (validate.rs).
- `form_matches` runs every second (6-field cron) and inline after each enqueue (best effort).

Online client (C10, flag F1):

- **`NetSim` class instead of free `net_*` functions:** like `Sim`, a wasm-bindgen class owns the session,
  inbox, snapshot, statics and events. It also has the `Sim` surface (`step` is a no-op), so `SimRunner`, the
  ring/pool pipelines and the worker are reused; online is `SimConfig.net` plus a branch in `SimRunner.tick`.
- **`net_advance(now_ms)` uses a latched input:** `push_inputs` keeps the newest `Input` command (buttons OR-ed),
  so the engine's input ring stays the only input path; the spec's `in_lo/in_hi` arguments are gone.
- **Feature `net` is on by default** in `rb_bin_wasm`, so `build:wasm` and the wasm32 clippy cover it.
- **First frame before `Welcome`:** header, statics (version 1) and one frame come from a placeholder world of
  mode 1, so the engine's contract check passes; the slot keeps that image until `Running`.
- **Tick-loop re-anchor:** the predicted tick moves by 0..4 per wakeup (stalls, catch-up, start at the server
  tick); `TickLoop` re-anchors the epoch after a wakeup where the tick moved by ≠ 1 (RESYNC when it moved
  backwards or by more than 4). Offline the tick always moves by 1, so nothing changes there.
- **Gaps:** no online decor world (F1's second, deco-only world) — online frames have no decor; no remote-avatar
  smoothing (C14); reconnect re-boots the engine (new `NetSim`, full state from the room) instead of `Hello` with
  `resume_tick` on the same session; the lobby takes a bearer token from `?token=` or an input (no login UI).
- No tests in this run (later ticket): netcode golden vectors, room/shard tests, loadbot (C9/C13) and Playwright.

## Client tiers B and D, clock, hidden tab (M3)

- **Clock offset sign (spec fixed):** `SimClock` takes `offsetMs = mainTimeOrigin - workerTimeOrigin`. The spec
  had the reverse; a worker starts after the page, so its `performance.now()` reads less at the same instant,
  and `now_main + offset` must give worker time.
- **Epoch pickup (A/D):** the ring source compares `EPOCH_SEQ` each frame (one `Atomics.load`) and re-reads the
  seqlock when it moved, besides the re-read on a RESYNC frame. Before any epoch, `renderTick` is `+Infinity`.
- **One tick loop for all tiers:** `shared/tick-loop.ts` (`TickLoop`: due ticks, max 3, backlog drop + RESYNC,
  pause/resume without catch-up, telemetry) drives a `TickPipeline`: `RingPipeline` (A in the worker, D on
  main) or `PoolPipeline` (B). The worker wraps it in `setTimeout`, the inline host calls it from rAF.
- **Host interface:** `host/sim-host.ts` (`SimHost`) is what the engine sees; `TierAHost`, `TierBHost`
  (`worker-host.ts`) and `InlineHost` implement it. `beforeFrame` (D ticks) and `afterFrame` (B posts input).
- **Tier B frame buffer:** `[slot image | 32 B telemetry | events]` (`shared/pool-layout.ts`). Tier B has no
  shared control block, so tick µs, drops, skipped snaps and worker-side lost events ride in each frame; main
  mirrors them into a plain `Int32Array` at the `CTRL` indices, so `EnginePerf` reads all tiers the same way.
- **Tier B seq:** the worker stamps `seq_begin`/`seq_end` (never 0) in each frame, because renderers key
  their upload policy on seq.
- **Tier B first frame:** the worker posts tick 0 right after `ready`; `TierBHost.start` waits for it so the
  contract is asserted before the first rAF.
- **Tier B allocation:** besides the `postMessage` clone, main makes a `FrameView` and one `Uint32Array` per
  received frame, and the worker rebuilds two views per returned buffer (a transfer arrives as a new object).
  Message objects and transfer lists are reused.
- **Tier B skipped snapshot:** a RESYNC flag of a tick whose snapshot found no free buffer is carried to the
  next posted frame; events keep accumulating (cap 1024, overflow counted).
- **Tier B input:** the batch keeps its cull rect as f32 and posts only on a command or a rect change; the
  worker's cull stays wide open until the first rect arrives.
- **Tier D clock start:** the inline loop starts on the first rAF frame, not at load, so there is no startup
  backlog. `stepTicks(n)` runs `n` ticks, flags the last snapshot RESYNC and restarts the clock.
- **`preview:noisolation` / `dev:noisolation`:** Vite `--mode noisolation` drops COOP/COEP, so the page gets tier
  B. Forcing `?tier=A` on such a page fails with an `unsupported` fatal.
- **Not done here (later tickets):** runtime smoke of B/D (T7, no browser was available to this run), the
  `SimClock`/pool unit tests (T6).
## 2D renderer (M2b)

- **`autoDensity: false`** (client spec §10.2 said `true`; spec fixed): `autoDensity` writes inline px sizes on the
  canvas, which would override the page CSS and stop the `ResizeObserver` from seeing window resizes.
- **Integer attributes:** PixiJS 8.23 binds `uint32x4` instance attributes of a `uvec4` input with
  `vertexAttribIPointer`, so the §15 fallback (float + `floatBitsToUint`) is not needed.
- **Ping-pong:** as in 3D, two fixed attribute pairs and a `uPrevIs1` uniform; each upload copies into the
  buffer's own array, so GL never sees a `SharedArrayBuffer` view.
- **Frame allocations:** `draw` passes one reused options object to `renderer.render` (passing the stage makes
  Pixi allocate one per call). Pixi's own internals are not audited for per-frame garbage.
- **Draw count:** 4 (ground and walls batch into one, plus decorations, projectiles, players). With `?debug`
  the count wraps the two GL indexed draw calls (`draw-counter.ts`); otherwise `stats` reports the planned
  count (static as 2).
- **Renderer switch:** `loadRenderer(location.search)` owns `?renderer=2d`, so `start.ts` needs no `gen:`
  markers. After `pnpm gen renderer --keep`, it is a constant pointing at the kept loader.
- **Verified:** `pnpm gen renderer --keep 2d|3d` only by `pnpm check` + `vite build` in a scratch copy; the 2D
  scene by a one-off headless Chrome screenshot (tier A, WebGL2). No Playwright, benches or T9.

## Client engine + 3D (M2)

- **Instanced ranges:** `Mesh` over `InstancedBufferGeometry` (with `instanceCount`), not `InstancedMesh`: the
  transform comes from the pose attributes, so `instanceMatrix` would be dead weight.
- **Ping-pong:** two fixed attribute pairs (`aPose0/1`, `aMeta0/1`) and a `prevIs1` uniform that picks which
  pair is `prev`, rather than swapping `setAttribute` each frame (WebGPU bindings stay stable). Upload policy as
  §9: same pair → nothing, one step → upload `curr` into the older pair and flip, else upload both.
- **Hidden instances:** scale 0 (degenerate triangles), not a clip-space collapse; same cost, simpler TSL.
- **`Uint32Array` meta:** read in TSL as `uvec4` (`gpuType = IntType`). Verified at runtime in headless Chrome,
  WebGPU and WebGL2 backends (kind, tint, flags and generation all render correctly).
- **three `info` counters:** `info.autoReset = false` with a manual `reset()` per `draw()`, because three's own
  rAF loop zeroes the counters between our draw and `stats()` (they read 0 otherwise).
- **Input merge:** commands other than `Input` (Join, Leave, invalid) queue in a 64-entry system queue in
  arrival order; the world validates and counts the invalid ones.
- **Projectile tint:** set from the owner's player tint on the spawn tick (snapshot writer), not stored in the
  sim.
- **Worker typing:** `sim-worker.ts` casts `self` to a small `WorkerScope` interface instead of adding the
  `webworker` lib, which conflicts with `DOM` in one tsconfig.
- **Tiers:** M2 implemented tier A only; M3 adds B and D (above). `?tier=` and `?backend=webgl2` override
  detection.
- **HUD pulled forward:** HP bar, respawn countdown, scoreboard, killfeed and the F3 debug panel ship in M2
  because the brief lists HUD; M3 keeps its accessibility and layout work.
- **Not done here (later ticket):** Playwright smoke, benches, the tier B/D paths, M2b replay.

## Sim core (M1) and server chunk C0

Where the code departs from `docs/specs/client.md` / `server.md`, or settles what they leave open. The specs are
updated to match.

- **`gen` fields are named `generation`.** `gen` is a reserved word in Rust 2024.
- **`pnpm generate:contract` writes by default; `--check` is appended by the gates.** The spec put `--check` in the
  script, but its own failure messages tell you to run the script to record a new version.
- **`Join` marks a pending teleport mask** that the next tick's prologue moves into `players.teleport`. Setting
  the bit in `apply` would be erased by that prologue before any snapshot saw it.
- **`Join` for a connected player and `Leave` for an absent one are rejected** and counted, like other invalid
  commands. This keeps a duplicated system command from respawning a player.
- **Capacity limits live in `rb_sim_contract`** (`PROJECTILE_CAP[_MAX]`, `DECO_CAP_MAX`, `EVENT_CAP`), so
  TypeScript gets them from the generated `C`.
- **An event's `tick` is the tick count of the snapshot that first shows it.**
- **A `FrameView` needs a filled slot header when it is built.** It reads capacity and offsets from it, so the M2
  worker must write the header of every slot before `ready`.
- **The state hash is word-wise FNV-1a 64** (one xor and multiply per u32), the cheaper of the two variants the
  spec allowed.
- **C0: one field walk feeds `state_hash`, `save_into` and `state_size_max`**, so they cannot cover different
  fields. `load` is two-pass (check everything, then store) and adds `WorldError::StateValue`: its input comes from
  the network. `Projectiles` and the event buffer implement `Clone` by hand to keep capacities for `copy_from`.

## Server spec (M5/M6): `docs/specs/server.md`

Design only; the implementation chunks C0–C14 follow these. Numbers match `docs/specs/server.md` §1.

- **D1, the shard never allocates or frees.** Rooms are built as `Box<Room>` on the side runtime and adopted by
  the shard. Closed or failed rooms and replaced sessions go back through the effects channel and are dropped on the
  side runtime. This is stricter than §3.2, which only rules out allocation inside the loop.
- **D2, accepted by `try_send` counts as delivered over WS.** Relay frames carry ticks `sent_upto+1..=t`, and
  state-sync deltas are encoded against the last value sent. The ack-based history-ring baseline in §16.2 is deferred
  to the datagram transport (M11). The ack fields stay in the wire format.
- **D3, a full input ring drops the incoming packet, not the oldest.** `rtrb` cannot evict from the producer side.
  §16.1 says "drop oldest"; the effect on the room is the same, since the ring is only full when the shard has stalled
  for about 1 s.
- **D4, input redundancy is 2 over WS**, sent in `Welcome`. It will be 4 over datagrams.
- **D5, catching up past 3 ticks shifts the room's epoch instead of skipping sim ticks.** Relay mode needs every
  tick simulated. Skipped wall-clock slots are counted in `ticks_dropped`.
- **D6, the WebSocket library is `tokio-tungstenite` 0.30**, for both the server and the loadbot.
  `Message::Binary(Bytes)` avoids a copy. `fastwebsockets` remains possible behind the `Transport` trait.
- **D7, the admin endpoint (`/metrics`, `/healthz`, `/readyz`) is a hand-written HTTP/1.1 responder in
  `rb_game_host`.** check-structure denies hyper and axum to every game crate.
- **D8, the API knows game servers from a static list `MATCHMAKING_GAME_SERVERS`** and reads their `game:srv:<id>`
  heartbeats through `rb_infra_cache`. That trait has no SCAN or sets. Agones or a registry stays open (§19 q6).
- **D9, the API ↔ game DTOs (`MatchSpecDto`, `ServerStatusDto`) live in `rb_game_ticket::directory`.** That crate
  is the only game crate the API may use.
- **D10, `bins/loadbot` gets the `game/ticket` edge.** It signs its own tickets with a load-test kid and runs
  against a node with `GAME_DIRECTORY=dev`. The `GAME_BINS.loadbot` rule in check-structure changes in chunk C8.
- **D11, online worlds run with `deco_count = 0`** on both the server and the client's predicted world, so decor
  is not ticked on the server, hashed, saved, replicated or rollback-copied. Online render decor comes from a
  separate local deco-only `World`. client.md keeps decor in `World` for offline M1–M3; this is the online config
  only. Since the online-bots change, D11 also covers bots (section "Online matches with bots" below).
- **D12, the room ticks from creation and has no lobby state.** Every join receives a full state transfer. Match
  phases are sim state.
- **D13, the room and the session share an `Arc<TickTimeline>`** (atomic epoch) so that `Pong` reports the room's
  fractional tick without a lock.
- **D14, no ts-rs for control messages.** The wasm decodes every server message, so TS only moves bytes between
  the WebSocket and the wasm.
- **The sim API follows client.md.** `server.md` §2 uses its `Command`, `WorldConfig`, `World` and `MAX_PLAYERS = 8`
  as they are, and asks for four additive `rb_sim_world` items (chunk C0): `save_into`/`load`, `copy_from`,
  `state_size_max` and `RULES_VERSION`.
- **The wire `InputFrame` is 8 B** (`buttons u16`, `move_x i16`, `move_y i16`, `aim u16`), which maps losslessly
  to `Command::input`. Relay tick blocks are therefore at most 72 B.
- **Match end is a room rule** (`ModeSpec.match_ticks`, scores = kills), so the sim needs no outcome API.
- **The 100-player row needs a contract change (flag F3).** The world is fixed at 8 players. M6 runs state sync for
  real as `arena8-sync` (8p @ 30 Hz, since 20 Hz is not an allowed `tick_hz`). The §16.6 100p @ 20 Hz budget is
  measured on the world-agnostic encoder with a synthetic crowd (B3).
- **State-sync mode is interpolation-only on the client in M6.** Own-entity prediction for that mode is an open item.

## Client spec (M1, M2, M2b, M3): `docs/specs/client.md`

Design decisions for the client rows. Each item points at the spec section that defines it.

- **M2b is not a v4 row.** This run defines it as renderer-pixi plus `pnpm gen renderer --keep`, because the
  worker rules say both renderers ship (v4 puts pixi in M9). (§0, §13)
- **Instances channel = two blocks**, `pose[N]` (f32×4) and `meta[N]` (u32×4), same stable slot index, same
  32 B per instance. Each block uploads with one native copy, with no JS de-interleave loop. (§4.4, §7.4)
- **Layer order from fixed slot ranges** (players, projectiles, deco by kind), not a per-tick sort, which
  would break stable slot indices. Renderers draw one mesh per range in that order. (§1, §10)
- **`seq_end` is a trailer word** at the end of the slot. **The slot ring adds a `WRITING` claim word**:
  HELD/WRITING form a Dekker handshake with seq-cst Atomics, and seq_begin/seq_end stay as a second check. (§8.2)
- **Events go in an SPSC ring in the SAB** (tier A/D), not a per-slot block, since the reader skips slots when
  frames drop. Tier B carries every tick's events in its frame buffer. (§8.3, §8.4)
- **The static channel is its own SAB region**, written once per `static_version`. (§7.5, §8.2)
- **ts-rs is not used in M1–M3.** `Command` is a byte layout in the input ring and uses the same `Layout`
  derive as the render contract. ts-rs returns with postcard control messages (M5). (§4)
- **New bin `rb_bin_contract_gen`** (`crates/bins/contract_gen`) writes `packages/contract/src/gen/layout.ts`
  (gitignored) and checks `crates/sim/contract/contract.fingerprint` (committed). A proc-macro must not write
  files, and `rb_bin_cli` may not depend on sim. `pnpm check` runs it before the `tsc` steps, so a fresh clone
  typechecks. (§5)
- **Renderers are workspace packages**, `packages/renderer-three` and `packages/renderer-pixi`, not
  `templates/`. Both ship and both are type-checked. `pnpm gen renderer --keep` deletes one and strips the
  marker blocks in `apps/web/src/app/renderer.ts`. (§10, §12)
- **No `vite-plugin-wasm`.** wasm-bindgen `--target web` loads the `.wasm` by URL. (§7.6)
- **wasm rustflags live in `apps/rust-api/.cargo/config.toml`** (`+simd128`, `--max-memory=64MB`), so clippy
  wasm32 and the build share artifacts. Rust never contracts to FMA and wasm SIMD f32 lanes are IEEE, so
  determinism holds. glam is not used in M1–M3. (§7.1)
- **`World::tick()` takes no dt.** dt is fixed by `WorldConfig::tick_hz`. (§6.2)
- **TS interpolates on `tick × 1/tick_hz` in f64**, and `header.sim_time` (f32) is debug only. (§8.5)
- **HUD is vanilla DOM** (v4 open question 3) and uses prebuilt string tables. (§11)
- **Tier B GC exception.** Tier B allocates per frame (postMessage wrappers and one FrameView per transferred
  buffer). The zero-allocation rule holds for tiers A and D. (§0.2, §8.5)
- **New determinism lints**: the f64 twins and the remaining transcendental methods go in
  `crates/sim/clippy.toml`, and check-structure rejects `usize`/`isize` struct fields in sim state. (§2.3)

## M0 foundation (S0 check script + M0)

### Fast gate: `pnpm check`

- `scripts/check.mjs` runs: `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`,
  `cargo clippy --target wasm32-unknown-unknown -D warnings` on the wasm crates (every non-proc-macro crate
  under `crates/sim/` plus `crates/bins/wasm`, found with `cargo metadata`), check-structure, ls-lint,
  `prettier --check`, `eslint`, and `tsc --noEmit` for every `apps/*` / `packages/*` with a `tsconfig.json`.
  No tests, no builds. Cargo steps run in series (they share the target lock); Node steps run in parallel.
- Each failure prints as one line `<step>  <file:line>  <message>`; `--scope rust|web`, `--only` and `--list`
  select steps. `gates:game` and `gates:web` call it with a scope, then build.

### check-structure: §3.2 rules

- Direct edges are read from each `Cargo.toml`; the transitive rules (sim on wasm32 stays inside an
  allowlist; room/shard pull no tokio; no game-side crate pulls axum, sqlx or utoipa) use
  `cargo tree -p <crate> -e normal` (wasm32 for sim), as §3.2 says.
- The sim external allowlist is the spec's (`glam`, `libm`, `serde`, `postcard`, `rand_core`, `bitflags`,
  `ts-rs`, plus `proc-macro2`/`quote`/`syn` for `contract_derive`) and their known transitive crates. A new
  sim dependency means adding it to `SIM_EXTERNAL_ALLOWED` on purpose.
- Source scans (HashMap, `Instant::now`, threads, serde_json in sim; clock in ticket/room; threads in
  net/host) repeat the clippy.toml bans as a cheap text check, so a crate without a clippy.toml is caught too.
- Sim layers (§3.5): math, rng, contract, contract_derive = 0; world = 1; netcode = 2; a crate may depend only
  on a lower layer. An unlisted sim folder is layer 1.
- `check-structure.test.mjs` covers the game-side rules since the M0 follow-up. Its external crates are empty
  path stubs, so it needs no registry cache (`node --test apps/rust-api/tools/check_structure/check-structure.test.mjs`).

### clippy.toml

- `crates/sim/clippy.toml` and `crates/game/room/clippy.toml` repeat the root settings, because clippy does
  not merge them. `hashbrown::HashMap` and `ahash::AHashMap` use `allow-invalid = true`: neither crate is a
  dependency, and without the flag clippy warns that the path does not resolve.

### API scope

- Contents: kernel (all), infra audit, cache, events, mailer, observability, pubsub, queue, ratelimit, security,
  sms, storage; modules auth, users, admin, appconfig (+ ports); `rb_app`; bins api, worker, cli.
- There are no chat, file, moderation, notification, photo, realtime, safety, subscription or support modules, and
  no image, push or store-receipt infrastructure. A game that adds such a module also adds the consumer ports it
  needs, with their adapters.
  - **There is no ban list.** A banned or suspended account is refused by its status, but nothing stops a purged
    banned member from signing up again.
  - The data export holds `account.json` and `consents.json`. The admin member search has no tier, flagged or
    open-report filters, and the directory returns no photo.
- The baseline migration holds only the tables of these modules.
- **Mail templates are vendored** in `crates/infra/mailer/templates/gen` (the four the kept modules send:
  `admin-invite`, `data-export-ready`, `email-changed-notice`, `otp-code`), because this repo has no email
  exporter. `build.rs` fails without a `manifest.json`. Edit the files by hand.

### Running the gate on Windows

- `.gitattributes` pins LF: with `core.autocrlf`, prettier failed on every file and `build-wasm.mjs` could not
  read `Cargo.lock`.
- `check.mjs` uses a shell only for the `.cmd` shims, so a Node path with a space works.
- `tsc packages/sim-wasm` needs `pnpm --filter rust-api build:wasm` once on a fresh clone.

### Web and workspace

- `apps/web`: Vite + TS, `src/{app,features,shared}`, COOP `same-origin` / COEP `require-corp` on dev and
  preview. Root `package.json`, `pnpm-workspace.yaml`, `turbo.json` rewritten for this repo; root
  `eslint.config.mjs`, `.ls-lint.yml`, `.prettierrc.json`, `.prettierignore` added. Prettier ignores Rust,
  TOML, SQL and `docs/` (spec documents keep their own layout).

## Sim test and bench tickets (client.md §14: T1–T5, T10, T11 for `rb_sim_*`)

- T2 tests the derive `compile_error!` rules with unit tests on the two expansion functions
  (`contract_derive/src/tests.rs`), not `trybuild`: no `.stderr` files tied to a floating `stable` compiler.
- T4 uses `allocation-counter` (dev-dependency): it owns the `#[global_allocator]`, so no crate of ours needs
  `unsafe` (the workspace forbids it), and it counts per thread.
- T10: native and wasm are compared through the same committed replays
  (`crates/sim/world/tests/fixtures/replay-*.txt`). `cargo test` holds the native build to their hashes,
  `scripts/check-wasm-hash.mjs` holds the shipped wasm to them.
- T11: `bench-gate` limits are absolute medians in `apps/rust-api/bench-gate.json`, about 2× the baseline and never
  above the spec budget (docs/performance.md). T8 (Playwright) numbers are not in it. No workflow was added.
- `pnpm gates:game` now also runs `pnpm test:game`, the wasm build, the hash check and `bench-gate`.
  `rb_sim_netcode` is not in `test:game`: its tests belong to the netcode tickets.

## State sync and loadbot (M6, chunks C11–C13)

- **Baseline = last accepted frame (D2).** "Delta against the client-acked baseline" (§16.2) is met by D2 on the
  WebSocket transport: a frame `try_send` accepts is acked, so `SyncClientState::commit` makes its records the
  baselines and a refused frame commits nothing. The ack history ring stays with the datagram transport (M11).
- **State sync sends no full state.** `Welcome` (`state_len = 0`) then full records; a resync is answered by a new
  `Welcome`. A full world transfer would also bypass interest management.
- **Shared `Bytes` covers events and state chunks only.** A `StateDelta` header has per-client fields, so equal
  whole frames cannot occur with the §4.6 layout.
- **The own entity is written before removals**, so it is current even under a very small budget.
- **A projectile's `QEntity.flags` is its owner slot** (the client needs it for the tint).
- **State-sync render time subtracts half the RTT** as well as the 2 interpolation ticks.
- **Loadbot** takes `lexopt` 0.3.2, signs its own tickets (D10) and writes HdrHistogram percentiles into
  `report.json`, plus `.hgrm` files with `--hdr-out`. No load was run in this change.

## Server test and load tickets (server.md §10: T1–T10, B1–B3, L1–L5)

Numbers are in docs/performance.md ("Server").

- **The LeadController gain spans the feedback delay.** `rate = 1 − clamp(error / ((32 + 2 × rtt/dt) × dt), ±0.03)`
  instead of `error / (8 × dt)`. The lead feedback is a minimum over 32 input packets and comes back after one RTT,
  so at 8 × dt the clock kept speeding up through that delay and the lead swung between −0.6 and +8 ms. With the new
  gain every T8 case settles within 2 s (±200 ppm, 0–40 ms jitter, 20–200 ms RTT). §5.10.3 is updated.
- **Session resume keeps the client clock and waits for fresh lead feedback.** Three faults made a resumed client
  run late or early, found by T3 at 100 ms RTT and confirmed in the browser:
  - The resume reset `ClockSync`, so the restart target came from a single Pong. A resume now keeps the samples
    when the tick rate is the same (`ClockSync::has_rate`).
  - The room's lead window still held the packets sent before the outage (−85 ms), and the client snapped on it.
    Lead feedback now counts once the room's `newest_tick` reaches `lead_from` (the restart target + 32), so the
    window holds only packets sent after the restart.
  - `catch_up` was capped at `max_predict` (16) and did not count the confirmed ticks of the resent backlog that move
    the prediction forward. It is now capped at `MAX_OWED = 64` (the room's applied ring) and reduced by the ticks
    `reconcile()` jumps. Ticks past `max_predict` stall and stay owed.
  Result: the T3 resume restarts with 0 stalls and the lead at its 2 ms target; in the browser the lead is 2.8 ms
  3.5 s after the resume.
- **The browser worker wakes on the net deadline.** `TickLoop` slept on the fixed 60 Hz grid, so the rate-adjusted
  net clock was sampled up to one frame late and the lead swung by a tick. The worker now asks the wasm for
  `net_next_wakeup_ms` and sleeps until then (engine `net-client`, `sim-runner`, `ring-pipeline`, `pool-pipeline`,
  `tick-loop`, `sim-worker`).
- **Contact corrections are rollback, not snapping.** When the own player touches a remote player that was
  predicted one RTT late, the confirmed collision moves the own player. T10 counts those frames apart (`CONTACT`)
  and moves the duel players mirrored so they never touch; it fails on any other jump over 3× the normal step.
- **T10 runs on the real stack through a TCP delay proxy.** The game socket is opened in the sim worker, where
  Playwright's WebSocket routing does not reach, so each page gets its own Node TCP proxy that holds every chunk
  50 ms each way. `page.route` rewrites `serverUrl` in the matchmaking answers to the proxy. Sign-in uses the stub SMS
  driver's log and a random `X-Forwarded-For` per user (the API runs with `TRUST_PROXY_HOPS=1`), so reruns stay
  under the per-IP OTP caps. `pnpm test:online` is a separate Playwright project, skipped without `ONLINE_API` and
  `ONLINE_API_LOG`. `E2E_ISOLATED_URL` and `E2E_NOT_ISOLATED_URL` move the two previews off 4173/4174 so another
  checkout's previews can stay up.
- **`?mode=<id>` picks the Quick match mode** in the lobby (`apps/web/src/features/match/lobby.ts`), so T10 can queue
  `arena8-sync` without a UI for it.
- **The debug probe reads the own slot and every player's x** (`playerX`, `playersX`). It read slot 0, so the page in
  slot 1 checked the other player's movement.
- **T9 uses a recorded net replay.** `client_e2e.rs` records one client's session (seed 0x7E9, 3 players on
  different simulated links, a join mid-run, 305 rollbacks) as text: every server message, every input and every
  stepping advance with its predicted tick and state hash. `UPDATE_GOLDEN=1` rewrites
  `crates/game/room/tests/fixtures/net-replay.txt`; otherwise native must reproduce it. `check-wasm-hash.mjs` feeds
  the same messages and inputs to the shipped wasm `NetSim` at the same times and compares every advance and the end
  stats. A change to the netcode or the sim that alters timing needs the fixture regenerated.
- **The fuzz crate is outside the workspace** (`apps/rust-api/fuzz`, own `[workspace]`, crate `rb_fuzz`): it needs
  nightly and `libfuzzer-sys`, which `pnpm check` and stable clippy must not build. It runs locally only (`cargo +nightly fuzz run
  <target>`); there is no fuzz workflow.
- **Loadbot `--rematch`** starts a new match id for a room when its match ends, so a soak keeps 40 rooms for an hour
  with matches shorter than that. Per-bot `joined_us` and the verify bot's `resyncs` are summed over the matches
  (they were overwritten on each match, which inflated the 1 h report's kbps about 200×).
- **macOS load runs use `GAME_SPIN_US=6000`.** macOS coalesces the shard's timers, so lateness p99 was about 1 ms
  with the default 250 µs spin even with the shard thread at the top QoS class. Linux is the reference platform for
  lateness.
- **A slow reader is closed by the writer's `write_timeout` (2 s), not by `Kick{SlowConsumer}`.** On a real socket
  that stops reading, the writer's flush times out first and the session ends; the room's `kick_after_drop_ticks`
  (also 2 s) only fires when the outbox fills without the flush blocking. T6 accepts either and checks that the slow
  reader is dropped while the other player keeps playing. §5.3.2 now says so.
- **The input rate limit drops messages, it does not kick.** §10 T6 said "rate limit → kick". A flood past the
  reader's limit is dropped silently and the session stays; T6 tests that. A kick for sustained floods is left open.
- **arena8-sync costs more than relay** (publish p99 about 4×, 220 against 280 stable rooms, downlink 2.8 against
  1.3 KB/s), so the §8 rule "at most the relay column's costs" is not met. It stays far inside the absolute budgets;
  §8 now records the measured cost.
- **Sync mode has no kills, deaths or match events on the client.** State sync sends entity records only, so the
  browser shows no score changes in `arena8-sync`. Reported, not built (out of scope here).
- **Notes, not changed:** the client's `stalls` counter counts once per `advance` call while prediction sits at
  `max_predict`, so an outage reads as about 50 stalls; the shard makes 17 one-time allocations at start-up (T4
  counts from after them); the shard's 64-slot effects retry array drops effects when it is full; `put_zigzag`
  masks values that do not fit their bit width without an error; random per-tick bot input makes nearly every tick
  roll back (597 of 600), so T3 and T9 use it as a worst case.
- **Not run:** L4 (`tc netem` needs Linux), mimalloc for L5 (no feature in `bins/game`; jemalloc and the system
  allocator were compared), the T10 GC check over 10 s (the net path runs in the worker, outside Playwright's heap
  metrics), and ticket verify timing.

## Deploy prep (Cloudflare Pages + Dokploy, docs/deploy.md)

- **Rust 1.99.1 is pinned for deploy builds** (both Dockerfiles and `scripts/build-pages.sh`, over `channel =
  "stable"` in `rust-toolchain.toml`): the newest stable at the time did not compile `apalis-redis` 0.7.4 (never-type
  fallback). Raise the pin together with that dependency.
- **The runtime images are `debian:trixie-slim` with `curl`, running as uid 65532.** The game image was distroless
  bookworm under a newer-Debian builder, and distroless has nothing to run a compose healthcheck with. The builder
  and the runtime are now the same release.
- **Migrations and the seed are a one-shot `migrate` service** that `api` waits for, not part of the API's start.
- **A web build with `VITE_API_URL` ignores `?api=`.** The lobby stores the access token, so on a deployed page a
  crafted link would otherwise send it to another host. Builds without the variable (dev, e2e) keep the override.
- **No `VITE_GAME_WS_URL`:** the match ticket already carries `serverUrl`.
- **COOP/COEP come from Cloudflare Pages `_headers`** (spec §15's first option), so `coi-serviceworker` is not used.

## Renderer upload and allocation (follow-up to T8)

- **2D uploads go straight to GL.** `InstanceUpload` writes the frame view into the buffers Pixi created, in
  place of `data.set` + `Buffer.update()` (client.md §10.2 updated). The CPU copy of up to 1.6 MB was half of
  the main thread's upload bytes. It uses `renderer.buffer.updateBuffer(...)` and Pixi's `GlBuffer.buffer`:
  recheck both when the Pixi pin moves.
- **2D bounds the GPU queue.** Uncapped, the page issued draws faster than the GPU ran them and a later
  `bufferSubData` blocked for up to 1 s. `GpuQueue` fences uploading draws and skips `draw` when the GPU is
  two draws further behind. The canvas keeps its last image. With vsync nothing is skipped. Uncapped rAF rates
  therefore count skipped draws too.
- **3D bounds the GPU queue the same way.** The cheaper 3D frame no longer throttled itself against the GPU:
  uncapped, single `render` calls blocked for 0.2–0.8 s (`origin/main`: longest frame gap 14–18 ms). The 3D
  `GpuQueue` marks every submitted draw (a fence on WebGL2, `onSubmittedWorkDone` on WebGPU), because a 3D draw
  costs the GPU much even without an upload. The two renderer packages share no runtime package, so each has
  its own small file.
- **3D renders straight to the canvas.** three's sRGB output drew a second full-screen pass into the canvas from
  a half-float target. The materials now encode sRGB themselves (client.md §10.1 updated): 8 draws, as the
  draw plan says. MSAA resolves in sRGB instead of linear, so edge pixels differ slightly.
- **3D has no three lights.** With `lighting.enabled`, three r187 walked the lights node graph on every render
  (`LightsNode.getCacheKey(true)`). `shading.ts` reproduces the Lambert result; a new light or a lit material
  has to be written there.
- **`StreamDrawUsage` for 3D instance attributes.** three re-uploads `DynamicDrawUsage` attributes on every
  render: 3.2 MB per frame at 100k instances, about half of it unchanged.

## Soak follow-up: L3 disconnects, outbox drops, macOS spin default

- **The L3 1 h soak's outbox drops came from the server's io threads.** With 10 CPU-bound processes beside the node
  (the shared machine's load peaks), 320 bots saw 2 924 outbox drops in 7 min while the shard thread, at the top
  priority since a63e193, kept its ticks. The session writers run on the `game-io` runtime at the default
  priority, so they waited behind the other processes, and a 4-frame outbox (about 67 ms at 60 Hz) filled. On
  macOS the `game-io` workers now start at the top thread priority, like the shard: same load, 0 drops. Linux is
  unchanged: a node there does not share its cores, and raising a normal thread's priority there needs
  `CAP_SYS_NICE`. The outbox depth stays 4.
- **The 10 disconnects came from the room's send order, and the drops set them off.** A room sent each tick's
  relay (or delta) and then the pending `MatchEvent::Ended`. With a writer that frees one outbox slot per tick, the
  relay took that slot on every Ending tick, so `Ended` was refused each time. A successful relay send also reset
  the drop timer, so `Kick{SlowConsumer}` never fired. The room then closed at `until_tick` and the bot saw a close
  without `Ended`, which it counts as a disconnect. The server logged nothing, which matches the 1 h run. Now
  `Ended` goes right after the frame of the end tick and before the Ending ticks' frames, in relay and sync. The
  order a client sees (ticks up to the end, then `Ended`) does not change. Test
  `ended_goes_out_through_a_slow_writer` fails on both modes without the change. §5.3 step 6 now states the order.
- **Default spin per OS:** `DEFAULT_SPIN_US` (rb_game_shard) is 6000 µs on macOS and 250 µs elsewhere. It replaces
  the earlier rule "macOS load runs use `GAME_SPIN_US=6000`": the default config now meets the lateness budget on
  macOS without env changes. The cost is the shard spinning the last 6 ms of each 16.7 ms tick, about a third of a
  core per shard. That is acceptable for a dev machine, and Linux keeps 250. `GAME_SPIN_US` still overrides it.
- **The loadbot reports why each bot disconnected** (`disconnect_reasons` in the report: connect, no_welcome,
  not_welcome, closed, kicked, send, session) and logs a kick's reason. The 1 h report had only the total.
- **Two flaky shard tests made deterministic** (`rooms_tick_on_their_deadlines_in_phase_order`,
  `drain_refuses_new_rooms_and_exits_when_empty`). The first counted ticks against "about 1 s" of eleven 100 ms
  sleeps, which overshoot under load; it now counts against the measured window. In the second, an empty draining
  shard may exit before the `Adopt` arrives, and the send handing the room back now also counts as refused. Both
  also failed now and then with the old 250 µs spin.
- **Drops at loadbot teardown, not explained:** after a run the server's `game_outbox_drops_total` rose by 0 to 44
  (31 after the 25 min soak; 4, 44, 0 and 8 after four 60–90 s runs), each time within the second in which the 320
  sessions closed, after the report's last scrape. Drops during the runs were 0. The bots now keep reading until the
  close; closing the writer's outbox before the close handshake did not stop them and was reverted. The count is
  teardown-only and not in the report.
- **Left as recorded:** the sync mode's publish cost against relay, and sync mode having no kills or match events on
  the client.

## Mobile web: touch controls and defaults (client spec §9.5)

- **Detection without user-agent sniffing:** `(pointer: coarse)` at start, then the last used input kind;
  `?touch=1|0` forces it.
- **Mobile defaults apply only when the page starts in touch mode:** PixiJS 2D if present (fill and draw cost
  on phone GPUs), else three.js; 8 000 decorations instead of 50 000. Query parameters win (`?renderer=`,
  `?deco=`, also spelled `?decos=`). The device pixel ratio cap of 2 already applied to every device and stays.
- **Aim from a stick is a direction in `ActionState`**, not a screen point, so neither renderer takes part.
- **Aim stick dead zone 20 %** (move stick 10 %), so a tap with a little jitter still counts as a tap.
- **Online held fire:** `NetSim::net_advance` used to clear the latched buttons after every call. It now keeps
  the held ones, and clears a short press only after a tick has run it, like the offline sim.

## Online matches with bots (server spec D11)

- **Bots fill the free slots of `arena8` and `arena8-sync`.** Matchmaking forms these with `min_players: 1` after
  `max_wait` 3 s (was 2 players, 10 s); 8 queued players still start at once. The match spec carries
  `bots: u8` (bit i = slot i, the slots `n..size` the roster leaves empty), `#[serde(default)]` so an older API's spec
  means no bots. `fill_bots`, `min_players` and `max_wait` are per mode in `domain/mode.rs`. `duel-dev` stays
  human-only, and so does the dev directory (its roster is open, so no slot is known to be free).
- **The mask reaches the clients through the state, not the wire.** The room builds its world with
  `bot_mask = connected_mask = bots`, so the bots exist from tick 0 at the spawn point of their slot. Every relay
  client loads the room's full state before it simulates (D12), and that state holds each player's flags (`BOT`) and
  bot fields (`bot_timer`, `bot_target`, wander point) and the `rng_bots` stream. The config masks are read only by
  `World::new` and are neither saved nor hashed, so a client that builds `online_world` with masks 0 and loads the
  state is the same world as the room's. A state-sync client renders the bots from the replica's player flags. No
  `Welcome` field was added, so `NET_PROTO_VERSION` (and `MATCHMAKING_GAME_PROTO`) stay 1 and the goldens hold.
- **Determinism.** Bots write their `Input` in `systems::bots`, the first system of `tick()`, from world state and
  `rng_bots` only, in every peer's sim. They are never in `TickInputs::active` (the room never issues a bot `Join`, and
  `TickInputs::from_world` now leaves bots out), so no bot input goes over the wire and a bot slot cannot cause a
  rollback. Prediction and rollback re-run the bots with the rest of the world.
- **No takeover.** A rostered human who has not connected yet, or who left, keeps today's behaviour: the slot stays
  empty (or in the world, idle, until the grace `Leave`). A bot never takes a human slot mid-match: that would need
  a bot `Join` at a confirmed tick and a way back for the human, which the room does not have. A session cannot
  join a bot slot (`RoomJoinError::NotInRoster`, rejected as `BadTicket`).
- **The room still closes when no human is connected** for `empty_close_ms`; bots do not keep it alive.
- **HUD:** the scoreboard and killfeed name slots from the frame's player flags: `You`, `BOT n`, `Pn`
  (n = slot + 1). Empty slots hide their row. The offline demo now shows `BOT 2`..`BOT 8` where it showed `Bot 1`..`Bot 7`.
- **Left as is:** the match result does not mark bot slots (a bot may be the `winner`; its roster entry is `None`).
  No backfill: a player who queues after a match formed gets the next match, not a bot's slot.

## Temporary email-only sign-in (`AUTH_EMAIL_BYPASS`) — remove before real users

- **What:** `POST /v1/auth/email-bypass` (`signInWithEmailBypass`, `{ "email", "consent"?, "device"? }`) signs in
  by email alone: no code, no mail. It normalizes and checks the address like `requestEmailOtp`, then runs the same
  sign-in as a verified email code (`UseCases::sign_in`, provider `EMAIL`): the member is found, linked or created,
  and the response is the token pair of `verifyEmailOtp`. A sign-up without a consent pair takes the current
  Terms/Privacy versions; without a device it opens a session on a fresh `WEB` device id.
- **Why:** the owner wants the online lobby playable now (type an email, press play) before the OTP UI exists.
- **Guard:** `AUTH_EMAIL_BYPASS` (default `false`; the route answers 404 when off). Production is allowed to turn it
  on (no boot refusal); the API logs a warning at startup when it is on. Rate limited per hashed client address
  like the OTP request route (10 per 10 minutes).
- **Risk:** while on, anyone can sign in as any address, including an existing member's. **Turn it off and delete
  the route, the flag and the lobby's email field before real users**; the lobby then needs the email-OTP flow.


## Open room (drop-in mode `open`, docs/specs/open-room.md)

- **A fourth mode, not a flag on `arena8`.** API `open` → game mode id 4 `open` (relay, 60 Hz, 8 slots, 30 min). A
  room that never fills up with a roster needs a different join rule (any user, a bot slot is taken over), and
  `arena8` keeps the D11 rule "no takeover" its matches were tuned for.
- **Takeover through the relay system commands already on the wire.** A bot slot becomes a human with
  `Leave{slot}` then `Join{slot, bot: false}` on the next tick (one system command per slot per tick); a human slot
  goes back with `Leave{slot}` then `Join{slot, bot: true}`. Every peer applies them like any join, bots stay out of
  `TickInputs::active`, so there is no new message, field or proto bump. The joining client gets the full state of
  the normal join path. The room's system queue grew from 8 to 16 commands (a takeover queues two).
- **Slots are claimed in the directory, not in Postgres.** The node publishes the human-held seats of each open
  room (`game:open:<id>`, TTL 6 s), and the API claims a free slot with the cache's atomic `incr`
  (`game:open:<id>:slot:<n>`, TTL 35 s, first caller wins). Room creation takes `game:open:new:<mode>:<region>` the
  same way, so two concurrent first Plays make one room. No new table or column: the request row is inserted
  already `matched`, so poll and rejoin read it as before.
- **The ticket comes in the create response** (`status: "matched"`, `match`), with no queue and no poll. The
  other modes still answer `queued`.
- **Shorter grace in open rooms (10 s, was 30 s):** a dropped player's slot goes back to a bot sooner. Inside it
  the slot stays theirs (rejoin keeps the slot); after it, rejoin answers `MATCH_NOT_LIVE` when someone else has it.
- **Lobby:** "Dev duel" shows only in a dev build: production refuses `duel-dev` (`UNKNOWN_MODE [422]`), and the
  button was visible there.
- **Left as is:** a room whose node dies is skipped once its seats key expires (6 s) and the match is older than
  20 s, then marked `ended`; its players see "connection lost" and press Play again. Open match results record
  the last human of each slot only.

## Netcode at real-world RTT: adaptive input delay and prediction window

- **Problem:** the client predicted at most `max_predict` = 16 ticks (267 ms) past the confirmed tick. At a steady
  depth of about `(RTT + lead) / dt + 1`, a 150 ms player sat at 15 of 16 and any jitter or TCP retransmit (which
  holds the relay stream about one more RTT + 20 ms) stalled the picture: 8 % of the time frozen at 150 ms / 1 %
  loss, 17 % at 300 ms (docs/performance.md, latency matrix).
- **Window:** the ring is now sized for 48 ticks (`max_predict` 48 in `RoomDefaults`, `MAX_PREDICT_CAP`), and the
  client adapts the window it predicts into: `ceil((2 × rtt + 20 ms + 4 × jitter + lead target) / dt) + 4 − D`,
  between 16 and 48. A LAN player keeps 16, so a held stream stalls as early as before. The resim cost of a full
  48-tick rollback is 40 µs native (`predictor_reconcile_48`, budget 4 ms). The predictor keeps 64 ticks of input
  history, so 48 is the largest window that leaves room for the queued own inputs.
- **Input delay `D` (0..=4 ticks):** one tick per 4 × dt (67 ms) of RTT, with hysteresis. The own input is sent for
  `input_tick` as before, but simulated D ticks later, so a 150 ms player predicts 2 ticks less and a 300 ms one 4
  less. That shortens every rollback and cuts the window needed. A LAN player has D = 0 and feels no change. It is
  a client-only change (`input_tick` is paced by the same lead controller), so the protocol is unchanged.
- **Jitter is the median absolute deviation** of the 16 RTT samples, not the mean: a retransmit-held Pong inflated
  the mean about 4× and the lead target, the window and the input delay followed it.
- **Lead snaps wait once settled.** On TCP a retransmit makes a burst of inputs late; the room's lead feedback is a
  minimum over 32 inputs, so the spike stays in it for a while and the old controller snapped the clock a full RTT
  early, then held it back, which froze the picture again. After 120 feedbacks within the threshold a large error
  now has to last 160 + rtt/dt feedbacks before it snaps; the rate (±3 %) still follows drift. The clock unsettles
  (snaps at once again) at start, resume, and when the tab dropped ticks. The 200 ms / 40 ms jitter case of
  `lead_settles_under_drift_jitter_and_rtt` still settles within 2 s.
- **`NetStats`** gains `input_delay` and `window` (appended; the TS reader and the wasm hash check read by index,
  so earlier fields keep their place). The net overlay shows them.
- **Left:** late inputs under 1 % loss at 300 ms (about 8 per second over 4 players) are TCP head-of-line blocking
  on the uplink: the input sits behind a lost segment for an RTT. The input delay cannot cover that without being
  RTT-sized itself. See the transport note below.

## Transport: stay on WebSocket for now; WebTransport datagrams are the next step if high-RTT play matters

- Measured (latency matrix, in-process TCP model): with no loss, a 300 ms player now has 0 freezes and 0 late
  inputs. With 1 % loss, the remaining freezes (0.2 % of the time at 150 ms, 1.7 % at 300 ms) and the late inputs
  are all head-of-line: a lost segment holds every message behind it for one RTT + 20 ms in both directions.
- **WebTransport** (HTTP/3, QUIC) datagrams would remove that: inputs are already redundant (each `Input` carries
  the last `input_redundancy` frames) and the relay can resend the missing ticks, so a lost datagram costs nothing
  but the next one. It runs in Chromium and Firefox; Safari support is recent, so check the target versions first. The cost:
  a QUIC server (`quinn`/`wtransport`), UDP through Dokploy/Traefik, a certificate the browser accepts for UDP,
  and keeping WebSocket as the fallback.
- **WebRTC data channels** (unreliable, unordered) give the same property, but need ICE/DTLS/SCTP and a signalling
  step on every join; heavier than WebTransport for a client–server game.
- **Decision:** not now. The adaptive window and input delay fix the steady case, which is what most players see
  (loss on a decent connection is well under 1 %). Revisit WebTransport when players at ≥ 150 ms RTT on lossy
  links (mobile) are a real share, measured from the client's `NetStats` (`stalls`, `snaps`, `window`).
