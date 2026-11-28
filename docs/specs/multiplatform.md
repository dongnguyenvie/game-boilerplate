# Multiplatform targets

Integration branch: `feat/multiplatform-base`. Feature PRs target this branch and
auto-merge into it; this branch merges into `main` once all targets work.

## Targets
- Web: `apps/web` (existing, Vite).
- Desktop: `apps/desktop`, Tauri 2 (Windows, macOS, Linux) wrapping the web build.
- Mobile: `apps/mobile`, Capacitor (iOS, Android) wrapping the web build.

## Shared
- `packages/platform`: adapter interface (storage, input/haptics, lifecycle,
  IAP/ads stubs) with web, tauri and capacitor implementations; game code only
  talks to this interface.
- Renderers (`renderer-pixi`, `renderer-three`), `engine`, `sim-wasm`, `contract`
  stay shared; the Rust server (`apps/rust-api`) is unchanged.

## Rules
- CI workflows stay `workflow_dispatch` only; gates run locally.
- No owner domains, IPs, hosts or emails (`pnpm check:strip`).
- Performance budgets in `docs/performance.md` apply per target.
