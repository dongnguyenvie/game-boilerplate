# rust-api

The one Cargo workspace of the game boilerplate (`docs/web-game-boilerplate.md` §3): the meta REST API
(kernel, infra, modules auth/users/admin/appconfig, `rb_app`, bins api/worker/cli), the deterministic
sim shared by the game server and wasm (`crates/sim`, `rb_sim_*`) and the game server crates
(`crates/game`, `rb_game_*`).

Crate names are `rb_<group>_<folder>`. Dependencies are pinned once, exact, in `Cargo.toml`
`[workspace.dependencies]`. The dependency rules of spec §3.2 are enforced by
`tools/check_structure/check-structure.mjs`.

Commands (from the repo root): `pnpm check` (fmt, clippy native, wasm32 and `agent-debug`, structure, the `check:*` tools, naming),
`pnpm gates:game`. Here: `pnpm --filter rust-api dev` (memory drivers), `pnpm --filter rust-api openapi`.
