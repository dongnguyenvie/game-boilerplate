# game-boilerplate

[![Rust](https://img.shields.io/badge/Rust-WASM-000000?logo=rust)](https://www.rust-lang.org)
[![WebAssembly](https://img.shields.io/badge/WebAssembly-sim-654FF0?logo=webassembly&logoColor=white)](https://webassembly.org)
[![PixiJS](https://img.shields.io/badge/2D-PixiJS%208-E72264)](https://pixijs.com)
[![three.js](https://img.shields.io/badge/3D-three.js%20WebGPU-000000?logo=threedotjs)](https://threejs.org)
[![Axum](https://img.shields.io/badge/server-Axum%20%C2%B7%20WebSocket-6f42c1)](https://github.com/tokio-rs/axum)
[![Turborepo](https://img.shields.io/badge/Monorepo-Turborepo-EF4444?logo=turborepo&logoColor=white)](https://turbo.build)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Vibe coding ready](https://img.shields.io/badge/vibe%20coding-ready-8A2BE2)](#built-for-vibe-coding-and-ai-agents)
[![AGENTS.md](https://img.shields.io/badge/AGENTS.md-included-blue)](AGENTS.md)

**A web multiplayer game boilerplate and starter kit: one deterministic Rust simulation compiled to WebAssembly runs
in the browser and on an authoritative Rust game server, with PixiJS (2D) and three.js (3D, WebGPU) renderers,
client prediction and rollback netcode, in one Turborepo monorepo.**

Use it to start a browser .io game, an arena or action multiplayer game, or a 2D / 3D web game that also ships to
mobile (Capacitor) and desktop (Tauri). It is ready for vibe coding with AI agents. Click **Use this template** on
GitHub to get your own copy.

- **Demo game:** top-down arena, 8 players at 60 Hz, plus up to 50,000 decorative entities as render load.
- **Rendering:** PixiJS (2D) and three.js (3D, WebGPU or WebGL2) read the same generated render contract.
- **Netcode:** input relay with client prediction and rollback; a state-sync mode at 30 Hz.
- **Backend:** a Rust REST API (axum, sqlx, Postgres, Redis) and a separate Rust game server (WebSocket).
- **Performance is the design goal:** budgets are written in the [specs](docs/specs), and measured results, misses
  included, in [docs/performance.md](docs/performance.md).

## Built for vibe coding and AI agents

Made to be built with Claude Code, Cursor, Codex, Copilot or any coding agent:

- [`CLAUDE.md`](CLAUDE.md) / [`AGENTS.md`](AGENTS.md): conventions, layout and rules the agent reads first
- Spec first: [docs/specs](docs/specs) holds the rules and performance budgets the code follows
- Agents can see the running game: `window.__agent`, `pnpm debug` and the `/debug/*` endpoints of an `agent-debug`
  game node ([docs/debug.md](docs/debug.md))
- Determinism and contract checks catch what an agent breaks: native and WASM state hashes must match, and the
  render contract is generated from Rust

## The web client

Opened without parameters, the web client is the single-player arena with bots. Add `?online` to open the online lobby:
**Quick match** or **Open room** (a shared room you drop into; humans take over bot slots,
[spec](docs/specs/open-room.md)). The lobby signs you in by email alone, a [temporary bypass](docs/decisions.md)
that the server has to enable.

| URL parameter | Values                                                          | Without it                             |
| ------------- | --------------------------------------------------------------- | -------------------------------------- |
| `renderer`    | `2d` (PixiJS), `3d` (three.js)                                  | 2D in touch mode, else 3D              |
| `backend`     | `webgl2`, `webgpu` (3D)                                         | chosen automatically                   |
| `mode`        | the Quick match mode, e.g. `arena8-sync`                        | `arena8`                               |
| `tier`        | `A` (SharedArrayBuffer), `B` (postMessage), `D` (inline, debug) | `A` if cross-origin isolated, else `B` |

[`apps/web/src/app/config.ts`](apps/web/src/app/config.ts) reads the others (`seed`, `deco`, `hz`, `dpr`, `zoom`,
`debug`).

## Architecture

```mermaid
flowchart LR
  subgraph Client["Browser, or the mobile and desktop shells"]
    Web["apps/web: boot, camera, HUD, lobby"] --> Engine["@repo/engine: clock, input, frames"]
    Web --> Platform["@repo/platform: storage, lifecycle, device"]
    Engine <--> Runner["sim runner: WASM sim + net client (a worker; tier D on the main thread)"]
    Engine --> Renderer["renderer-pixi or renderer-three"]
  end
  Web -- REST --> API["rb_bin_api"]
  Runner -- "WebSocket /play" --> Game["rb_bin_game: shards and rooms, native sim"]
  API --> PG[(Postgres)]
  API --> Redis[(Redis)]
  Worker["rb_bin_worker (DEPLOY_MODE=cluster)"] --> PG
  Worker --> Redis
  Game --> Redis
```

- The sim (`rb_sim_*`) has no threads, clock or I/O. Native and WASM builds must produce the same state hashes.
- `rb_sim_contract` defines the render data layout. `@repo/contract` reads it through TypeScript generated from Rust.
- The API does matchmaking and signs a join ticket. The ticket names the game server, which verifies it. Redis holds
  the game server directory.
- With `DEPLOY_MODE=single` (the default) `rb_bin_api` also runs the queue workers, the events relay and the
  schedules. `DEPLOY_MODE=cluster` moves them to `rb_bin_worker`.
- `apps/mobile` (Capacitor) and `apps/desktop` (Tauri 2) load the same web build. Native behaviour is behind
  `@repo/platform` ([spec](docs/specs/multiplatform.md)).
- In dev builds, `window.__agent` and `pnpm debug` give coding agents the client's state and logs, and a game node
  built with `agent-debug` serves `/debug/*` ([docs/debug.md](docs/debug.md)). Production builds have neither.

Details: [client spec](docs/specs/client.md), [server spec](docs/specs/server.md). The original design,
[docs/web-game-boilerplate.md](docs/web-game-boilerplate.md) (Vietnamese), is read together with
[docs/decisions.md](docs/decisions.md), which records where the code differs.

## Repository layout

| Path                                                | Contents                                                                                             |
| --------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `apps/web`                                          | Vite client: boot, controls, HUD, online lobby, Playwright tests (`e2e/`), `pnpm debug` (`scripts/`) |
| `apps/mobile`                                       | Capacitor iOS and Android apps around the web build ([README](apps/mobile/README.md))                |
| `apps/rust-api`                                     | the Cargo workspace ([README](apps/rust-api/README.md)), SQL migrations, Dockerfiles, fuzz targets   |
| `apps/desktop`                                      | Tauri 2 shell around the web client ([README](apps/desktop/README.md))                               |
| `packages/engine`                                   | the client engine: tiers, worker host, sim clock, input, net client, frame rings                     |
| `packages/renderer-pixi`, `packages/renderer-three` | the 2D and 3D renderers                                                                              |
| `packages/contract`                                 | render contract views over the generated layout                                                      |
| `packages/sim-wasm`                                 | TypeScript wrapper of the WASM sim (`pkg/` is generated)                                             |
| `packages/platform`                                 | storage, lifecycle and device behind one interface, for web and native shells                        |
| `scripts`                                           | `pnpm check`, code generators, WASM build, benches, Cloudflare Pages build                           |
| `patches`                                           | the pinned three.js patch                                                                            |

Crates in `apps/rust-api/crates` are named `rb_<group>_<folder>` (`modules` → `rb_mod_*`, `bins` → `rb_bin_*`;
`app` is `rb_app`).

| Group             | Contents                                                                    |
| ----------------- | --------------------------------------------------------------------------- |
| `sim`             | contract (and derive), math, rng, world, netcode                            |
| `game`            | game server: ticket, room, shard, net, host, app                            |
| `bins`            | api, worker, cli, game, wasm, contract_gen, loadbot                         |
| `modules`         | auth, users, admin, appconfig, matchmaking, and their `*_port` crates       |
| `kernel`, `infra` | shared API foundations and adapters                                         |
| `app`             | `rb_app`: the API's composition, shared by `rb_bin_api` and `rb_bin_worker` |

## Quick start

You need Node (version in `.nvmrc`), the pnpm version in `package.json` → `packageManager`, `rustup` and the
`wasm-bindgen` CLI at the version the workspace pins. `apps/rust-api/rust-toolchain.toml` pins Rust 1.99.1 with the
`wasm32-unknown-unknown` target, and `rustup` installs both on the first `cargo` call there:

```sh
nvm use
cargo install wasm-bindgen-cli --version =0.2.130 --locked
pnpm install
pnpm generate                  # TypeScript render contract + WASM sim (both gitignored)
pnpm --filter web dev          # http://localhost:5173, single-player
```

Rust is pinned because a newer stable did not compile a dependency ([why](docs/decisions.md)).
`apps/desktop/src-tauri` is a Cargo workspace of its own, with the same pin in its own `rust-toolchain.toml`.

### Local online stack

This needs Docker, or Podman with a `docker` command that runs it. The helper script starts throwaway Postgres and
Redis containers on ports 55400 and 55401 and applies the migrations. The binaries do not load `.env` files, so
export the variables in each terminal.

```sh
cd apps/rust-api
bash scripts/test-stack.sh up
```

In **two terminals**, both in `apps/rust-api`:

```sh
set -a; . ./.env.example; set +a        # dev defaults, including public dev ticket keys
eval "$(bash scripts/test-stack.sh env)" # DATABASE_URL and REDIS_URL of the containers
export CACHE_DRIVER=redis PUBSUB_DRIVER=redis QUEUE_DRIVER=redis
export AUTH_EMAIL_BYPASS=true CORS_ALLOWED_ORIGINS=http://localhost:5173
```

```sh
# terminal 1: seed reference data once, then the API on :7001
cargo run -p rb_bin_cli -- seed && cargo run -p rb_bin_api

# terminal 2: the game server on :7000
cargo run -p rb_bin_game
```

On macOS the AirPlay Receiver listens on port 7000. Turn it off (System Settings → General → AirDrop & Handoff), or
move the game server with `GAME_BIND=0.0.0.0:7100 GAME_PUBLIC_URL=ws://localhost:7100/play`.

Then run `pnpm --filter web dev` in a third terminal and open <http://localhost:5173/?online>. A dev build also has
a **Dev duel** button (two players, no bots). `bash scripts/test-stack.sh down` removes the containers.

To run the production images instead, see [Run the stack locally](docs/deploy.md#run-the-stack-locally).

## Commands

Run from the repository root.

| Command                           | What it does                                                                                                                                               |
| --------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `pnpm check`                      | the fast gate: format, clippy (native and wasm32), contract, structure, naming, ESLint, types. No tests or builds. `--list`, `--only`, `--scope rust\|web` |
| `pnpm format`                     | Prettier and `cargo fmt`                                                                                                                                   |
| `pnpm generate`                   | render contract TypeScript and the WASM sim; `pnpm generate:contract` for the first only                                                                   |
| `pnpm --filter web build`         | type check and production build of the client (after `pnpm generate`)                                                                                      |
| `pnpm --filter web preview`       | serve that build; `preview:noisolation` drops COOP/COEP (tier B)                                                                                           |
| `pnpm --filter mobile sync`       | web build into the iOS and Android projects; `ios` and `android` also launch them ([README](apps/mobile/README.md))                                        |
| `pnpm gen renderer --keep 2d\|3d` | remove the other renderer; preview with `--dry-run`                                                                                                        |
| `pnpm --filter rust-api openapi`  | write the API's `openapi.yaml`                                                                                                                             |
| `pnpm --filter desktop dev`       | Tauri shell on the web client's dev server ([apps/desktop](apps/desktop/README.md))                                                                        |
| `pnpm --filter desktop build`     | the web client's build and the native package of the shell; not part of root `pnpm build`                                                                  |
| `pnpm debug snapshot`             | headless Chrome on the dev server: state, logs and a screenshot in `.debug/` ([docs/debug.md](docs/debug.md))                                              |
| `pnpm debug game`                 | a local game node with `/debug/logs` and `/debug/rooms` (no Redis); `pnpm debug snapshot --game=` plays on it and reads them back                          |
| `pnpm gates:web`                  | web checks, wasm parity, platform tests, web build                                                                                                         |

`pnpm check --list` names every step; it also covers the desktop shell's Rust, the `agent-debug` build and the
rust-api `check:*` tools. Tests, benches and load tools are not part of `pnpm check`.
[docs/performance.md](docs/performance.md) says how to run the benches, the Playwright suites (`test:e2e`,
`test:perf`, `test:online` in `apps/web`) and the load bot (`rb_bin_loadbot --help`). Fuzz targets run locally
([README](apps/rust-api/fuzz/README.md)).

## Start a new game from this

Follow the fork guide, [docs/new-project.md](docs/new-project.md). `pnpm check:strip` looks for leftovers of this
project in your fork. It is meant to fail in this repository, and `pnpm check` does not run it.

## Deploy

[docs/deploy.md](docs/deploy.md) has the settings, variables and checks.

- **Images:** the API and game images go to GHCR through two GitHub workflows that are started by hand.
- **Servers:** a Dokploy Compose service runs `docker-compose.prod.yml`, or `docker-compose.prod-shared.yml` on a
  server with a shared Postgres and Redis.
- **Web:** Cloudflare Pages builds it with `bash scripts/build-pages.sh`.

Before real users, turn off and remove `AUTH_EMAIL_BYPASS`: while it is on, anyone can sign in as any email address.

## Working on the code

Coding agents start at [CLAUDE.md](CLAUDE.md). Its rules apply to people too.

## License

[MIT](LICENSE) © 2026 Dong Nguyen (Nolan)
