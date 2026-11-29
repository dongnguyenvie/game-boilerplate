# apps/rust-api

Read the [root CLAUDE.md](../../CLAUDE.md) first. Commands below run in this directory.

## Crate map (`crates/`)

| Group     | Crates                                                     | May depend on                                                     |
| --------- | ---------------------------------------------------------- | ----------------------------------------------------------------- |
| `sim`     | contract, contract_derive, math, rng, world, netcode       | `sim` and a short list of external crates                         |
| `game`    | ticket, room, shard, net, host, app                        | per crate: room and ticket have no clock; room and shard no tokio |
| `modules` | auth, users, admin, appconfig, matchmaking, `*_port`       | itself, ports, kernel, infra (matchmaking also `rb_game_ticket`)  |
| `kernel`  | config, core, db, http, platform, testkit                  | kernel                                                            |
| `infra`   | one adapter per concern (cache, queue, mailer, storage, …) | kernel, infra                                                     |
| `bins`    | api, worker, cli, game, wasm, contract_gen, loadbot        | differs per bin                                                   |
| `app`     | the composition of the API (`rb_app`)                      | modules, ports, kernel, infra                                     |

`tools/check_structure/check-structure.mjs` has the exact rules. A module is layered `domain` / `app` / `infra` /
`http`, and `domain` imports no other layer and no I/O library.

## Cargo commands

```sh
cargo build -p rb_bin_api                          # or any crate you touched
pnpm -w check --scope rust                         # fmt, clippy (also agent-debug, desktop), structure, check:*
pnpm check:structure                               # dependency rules only
cargo build -p rb_bin_game --profile game-release  # production game server
cargo build -p rb_bin_game --features agent-debug  # local only: /debug/* on the admin port (docs/debug.md)
pnpm build:wasm                                    # optimized wasm sim (build:wasm:dev skips wasm-opt)
pnpm dev                                           # rb_bin_api; needs the environment exported
pnpm db:migrate                                    # also db:status, db:new, seed (need DATABASE_URL)
pnpm openapi                                       # writes openapi.yaml
bash scripts/test-stack.sh up                      # throwaway Postgres + Redis; also env, down
```

The binaries do not load `.env` files. [.env.example](.env.example) documents the settings; the
[README](../../README.md#local-online-stack) shows how to export them.

## Rules

- `unsafe` is forbidden. Clippy warnings fail the check, `unwrap` and `expect` included.
- **Determinism** (`crates/sim`): no threads, clock, async or `HashMap`; use `rb_sim_math` for math that can differ
  between native and wasm. `crates/sim/clippy.toml` lists the banned calls.
- **Allocation:** sim, netcode, room and shard allocate in constructors only
  ([server spec](../../docs/specs/server.md) §7).
- `pnpm check` runs clippy on the workspace without features, then on `rb_bin_game` with `agent-debug`
  (`clippy-agent-debug`), and the Node checks `check:migrations`, `check:schema-names` and `check:user-data`.
  `check:migrations` compares with `origin/main`; in a fork set `MIGRATIONS_BASE_REF=upstream/main`.
- Wire format or sim changes affect both the server and the wasm client: build both.
- The runtime Dockerfiles and the Pages build pin Rust; see `docs/decisions.md` before raising the pin.
