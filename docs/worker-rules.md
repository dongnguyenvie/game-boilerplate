# Worker rules (every task)

[CLAUDE.md](../CLAUDE.md) is the entry point: project map, definition of done (`pnpm check` green + it builds, no
slow tests), conventions, **never trigger GitHub Actions**, docs to update. Follow it. This file adds what a
dispatched worker needs.

- Spec: `docs/web-game-boilerplate.md` (v4). Follow its structure, crate naming (`rb_<group>_<name>`), dependency rules (§3.2) and principles (§1). Where you must deviate, add an entry to `docs/decisions.md`.
- Design specs for implementation live in `docs/specs/`. Implementation tasks follow them; if a spec is wrong, fix it in the same PR and say so in the report.
- **Performance is the design goal**: budgets in §14 (client) and §16.6 (server). Zero allocation in hot loops (Rust and TS), no per-frame GC. Measuring happens in the final test tickets, not in implementation tasks.
- Both renderers ship: `renderer-pixi` (2D) and `renderer-three` (3D) read the same render contract. `pnpm gen renderer --keep 2d|3d` removes the other one.
- Demo game: top-down arena, 8 players @ 60 Hz, input relay + rollback netcode (§16.2), plus up to 50k decorative entities for render stress. ECS: hand-written SoA.
- Node: `nvm use` (.nvmrc) and the pnpm version the repo pins. Containers: Podman locally (named volumes only).
- Deliverable: commits on your branch (based on latest origin/main), pushed, and a PR to `main` (`gh pr create`, body lists evidence). Do not merge; the coordinator merges.
- Report with worker_done: what was built, commands run and their results, known gaps. Keep it short.
