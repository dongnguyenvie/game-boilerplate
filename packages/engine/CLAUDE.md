# packages/engine: the client pipeline

Read the [root CLAUDE.md](../../CLAUDE.md) first. Design: [client spec](../../docs/specs/client.md) §8, and
[server spec](../../docs/specs/server.md) §5.10 for the net path.

## Flow

input → input ring → sim (WASM) → frame snapshot → frame source → `RendererAdapter.draw(prev, curr, alpha)`

| Path (`src/`)       | Role                                                                                 |
| ------------------- | ------------------------------------------------------------------------------------ |
| `engine.ts`         | `createEngine`: tier choice, frame loop                                              |
| `host/`             | runs the sim in a worker (`worker-host.ts`) or on the page thread (`inline-host.ts`) |
| `worker/`           | the worker entry and the buffer-pool pipeline                                        |
| `shared/`           | rings, memory layouts, worker protocol, tick loop, `SimRunner`                       |
| `frame/`, `clock/`  | frame sources and the interpolation clock                                            |
| `input/`            | keyboard, mouse and touch to commands                                                |
| `net/`              | `NetClient`: the WebSocket of online play, on the sim's thread                       |
| `render/adapter.ts` | the interface both renderers implement                                               |

## Tiers

| Tier | Frames move by                | When                              |
| ---- | ----------------------------- | --------------------------------- |
| A    | `SharedArrayBuffer` slot ring | the page is cross-origin isolated |
| B    | `postMessage` buffer pool     | it is not                         |
| D    | sim on the page thread        | debugging, `?tier=D`              |

A change to the frame transport or the worker protocol must work in all three. `pnpm --filter web dev:noisolation`
serves the page without isolation.

## Rules

- **No allocation per frame or per tick** (client spec §0.2): no `new`, literals, per-frame closures, `subarray()`,
  string building, `map`/`filter`, destructuring of arrays or `for…of` over arrays. Create views and scratch objects
  at init or resize and use indexed `for` loops. Tier B's message objects are an accepted exception.
- Frame data is read through the views of `@repo/contract`. Do not hard-code offsets.
- A change to `render/adapter.ts` updates both `renderer-pixi` and `renderer-three`.
- Check with `pnpm check` and `pnpm --filter web build` (after `pnpm generate`). The allocation ceilings are tested
  by `apps/web/e2e/heap.spec.ts`, a slow test for performance tasks.
