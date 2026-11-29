# CLAUDE.md

Instructions for coding agents. [README.md](README.md) has setup, the local online stack and all commands.

## Project map

| Task                                    | Where                                                                    |
| --------------------------------------- | ------------------------------------------------------------------------ |
| Game rules, state, physics, bots        | `apps/rust-api/crates/sim/world`                                         |
| Render data layout                      | `apps/rust-api/crates/sim/contract` → `packages/contract`                |
| Wire protocol, prediction, state sync   | `apps/rust-api/crates/sim/netcode`                                       |
| WASM exports, culling, snapshot writing | `apps/rust-api/crates/bins/wasm`, `packages/sim-wasm`                    |
| Rooms, shards, sockets, tickets         | `apps/rust-api/crates/game`                                              |
| REST API, matchmaking, auth             | `apps/rust-api/crates/modules`                                           |
| Worker, tiers, clock, input, net client | `packages/engine`                                                        |
| 2D and 3D drawing                       | `packages/renderer-pixi`, `packages/renderer-three`                      |
| Storage, lifecycle, device, shells      | `packages/platform` (`docs/specs/multiplatform.md`)                      |
| iOS and Android apps (Capacitor)        | `apps/mobile` ([README](apps/mobile/README.md))                          |
| Boot, camera, HUD, lobby                | `apps/web/src`                                                           |
| Tauri 2 shell, its platform adapter     | `apps/desktop` ([README](apps/desktop/README.md))                        |
| Agent debug API, `pnpm debug`           | `apps/web/src/features/agent-debug` ([docs](docs/debug.md))              |
| Game server `/debug/*` (`agent-debug`)  | `apps/rust-api/crates/game/host/src/admin.rs`, `game/app/src/observe.rs` |

More rules: [apps/rust-api/CLAUDE.md](apps/rust-api/CLAUDE.md), [packages/engine/CLAUDE.md](packages/engine/CLAUDE.md).

## Read before changing

- `docs/specs/` (`client.md`, `server.md`, `open-room.md`, `multiplatform.md`): follow them. If a spec is wrong, fix it in the same PR
  and say so in your report.
- `docs/web-game-boilerplate.md` (v4, Vietnamese) is the original design. It also names things that were never
  built, so check the code. `docs/decisions.md` records the differences.
- Orca or other dispatched workers: also [docs/worker-rules.md](docs/worker-rules.md).

## Build and check

Run `nvm use` first and use the pinned pnpm.

```sh
pnpm generate                 # needed once, and after contract or sim changes
pnpm check                    # fmt, clippy, contract, structure, naming, ESLint, types
```

**Definition of done:** `pnpm check` is green **and** what you touched builds:

- Rust: `cargo build -p <crate>` in `apps/rust-api`
- sim or `bins/wasm`: `pnpm --filter rust-api build:wasm`
- web or packages: `pnpm --filter web build`
- desktop: `pnpm --filter desktop build` (compiles `apps/desktop/src-tauri`, its own Cargo workspace)

Do not run or write slow tests (`cargo test` suites, `pnpm gates:game`, `pnpm test:game`, Playwright, benches,
load tests, fuzzing) unless the task is a test or performance task. Small compile-only checks are fine.

## Never trigger GitHub Actions

Never run `gh workflow run` or start a workflow any other way. Every workflow must use only `on: workflow_dispatch`.

## Conventions

- Crates are `rb_<group>_<folder>` (`rb_mod_*` for modules, `rb_bin_*` for bins, `rb_app`). Rust files and folders
  are `snake_case`, TypeScript ones `kebab-case`.
- Dependency rules between crates are enforced by `apps/rust-api/tools/check_structure/check-structure.mjs`. Change
  the code, not the rule, unless the task is to change the design.
- Pin each Rust dependency once, exact, in `[workspace.dependencies]`.
- Performance is the design goal. **No allocation in hot loops** (sim tick, snapshot write, netcode, room step and
  publish, every browser frame), in Rust or TypeScript. The rules and accepted exceptions are in
  `docs/specs/client.md` §0.2 and `docs/specs/server.md` §7.
- Both renderers read the same render contract. A change to it or to `RendererAdapter` must update both.
- `packages/contract` keeps the Rust sim and the web client in step. Its layout is generated
  (`packages/contract/src/gen`, gitignored): never edit it. After a layout change, bump `RENDER_CONTRACT_VERSION`
  in `crates/sim/contract/src/registry.rs`, run `pnpm generate:contract` and commit `contract.fingerprint`. It does
  not cover the REST API: `apps/web/src/features/match/match-api.ts` is written by hand.

## Tables that must stay in step

Adding or changing a game mode means checking every row:

| File                                                          | Table                                                  |
| ------------------------------------------------------------- | ------------------------------------------------------ |
| `apps/rust-api/crates/modules/matchmaking/src/domain/mode.rs` | `MODES`: API name, mode id, matching rules             |
| `apps/rust-api/crates/game/app/src/modes.rs`                  | `MODES`: room settings per mode id                     |
| `apps/rust-api/crates/sim/netcode/src/lib.rs`                 | `online_world`: client world and tick rate per mode id |
| `apps/rust-api/crates/bins/loadbot/src/args.rs`               | `SCENARIOS`                                            |
| `apps/web/src/features/match/lobby.ts`                        | `MODES`, `MODE_HZ`                                     |

The API name and the game name can differ (`duel-dev` is `duel` on the server).

## Other traps

- `patches/three@0.187.0.patch` is tied to the exact three version. A three upgrade must redo the patch, or drop it
  and measure allocations again (`docs/decisions.md`).
- `docker-compose.prod.yml` and `docker-compose.prod-shared.yml` must stay in step. A new variable also goes in
  `.env.prod.example`.
- To see what the client does, use `pnpm debug snapshot` against the dev server ([docs/debug.md](docs/debug.md)).
  Online: `pnpm debug game`, then `pnpm debug snapshot --game=` also saves the game node's rooms and logs, and on a
  desync both states and `desync-diff.txt` (`--desync` forces one; `pnpm debug diff` compares two states).
  `VITE_AGENT_DEBUG` is for local builds only; never set it on a deployed one.
- `AUTH_EMAIL_BYPASS` is a **temporary** sign-in without proof of identity. Do not build on it or turn it on by
  default; it is removed before real users (`docs/decisions.md`).
- The ticket keys in `.env.example` are public. Never deploy them or commit real secrets.
- `pnpm gen renderer --keep 2d|3d` edits the blocks marked `gen:` in the web app. Keep the markers.
- `pnpm check:strip` is the fork guide's leftover check ([docs/new-project.md](docs/new-project.md)). It fails in
  this repository by design and is not part of `pnpm check`.

## Docs to update

| Change                                        | Update                                                        |
| --------------------------------------------- | ------------------------------------------------------------- |
| A deviation from the spec, or a design choice | `docs/decisions.md` (newest first)                            |
| A measured number or budget result            | `docs/performance.md`, with machine and method; report misses |
| Behaviour a spec describes                    | that file in `docs/specs/`                                    |
| Deploy settings or variables                  | `docs/deploy.md`                                              |
| A command, path or setup step                 | `README.md` and the `CLAUDE.md` files                         |

## Delivering

Branch from the latest `origin/main` and open a PR to `main` whose body lists the evidence. Do not merge it.
