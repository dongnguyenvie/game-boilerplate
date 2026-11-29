# Performance

Budgets: `docs/specs/client.md` §0.2, §3.2, §6.6, §6.7, §7.4 and `docs/specs/server.md` §2, §9.
This file records the sim (`rb_sim_*`, `rb_bin_wasm`) numbers, then the browser numbers of the client (engine and
renderers), then the server numbers (`docs/specs/server.md` §8, §10) in the last section.

## Capacitor app on the iOS Simulator (2026-11-28)

Apple M4, macOS 26.1, Xcode 26.3, iPhone 17 simulator with iOS 26.3.1, Debug build of `apps/mobile`, single player,
portrait. Method: `window.__game.read()` (`MOBILE_QUERY=debug` and `renderer=3d&debug`), logged by a probe script
added only to a copy of the built app. A simulator uses the Mac's CPU and GPU: this shows that the app runs, and it
is **not** a phone budget result. No device has been measured.

| Renderer | Tier, backend | First tick | At 25 s: fps, frame p95, draw | Draw calls, triangles |
|---|---|---|---|---|
| 2D (PixiJS) | B, WebGL2 | 1.9 s after a simulator reboot | 60, 17 ms, 0 ms | 4, 16 528 |
| 3D (three.js) | B, WebGL2 | 1.6 s | 60, 17 ms, 2 ms | 8, 124 098 |

## Reference run (2026-11-27)

Apple M4 (10 cores, 16 GB), macOS 15.5, rustc 1.99.1, Node 24, criterion 0.8.2. The machine was a shared
developer machine (load average about 2). Code: this PR on `main` at `47c005e` (M5). Ranges span the runs made
for this ticket.

- **Native:** criterion medians, cargo profile `game-release`.
- **Wasm:** `scripts/bench-wasm.mjs`: the shipped build (`wasm-release` + `wasm-opt -O3`, simd128) under Node (V8),
  600 warm-up ticks, then 3 000 timed ticks. It is **not** a browser worker.
- **Load:** "50k" is 8 bot players, 256 projectile slots and 50 000 decorations at 60 Hz. "arena8" is the online world:
  8 players all firing, no decorations.

## Budgets

| Budget | Limit | Measured (median) | Result |
|---|---|---|---|
| `World::tick` native, 8p + 50k | ≤ 1.5 ms | 0.055 ms | **met** |
| `World::tick` in wasm, desktop (timed as `Sim::step`: merge, apply, tick, copy events) | ≤ 3 ms | 0.059 ms (p99 0.065) | **met** (Node) |
| `Sim::write_snapshot` in wasm, all 50k visible | ≤ 1 ms | 0.057 ms (p99 0.061) | **met** (Node) |
| `Sim::write_snapshot` in wasm, 48 × 28 u camera | ≤ 1 ms | 0.074 ms (p99 0.082) | **met** (Node) |
| `state_hash`, 50k, native | ≤ 1 ms | 0.51–0.54 ms | **met** |
| `Pcg32` draw | < 2 ns | 0.93–1.00 ns | **met** |
| `copy_from`, arena8 (rollback ring) | ≤ 10 µs | 0.093 µs | **met** |
| Predicted step, arena8: `apply` + `tick` + `copy_from` (sim part only, no netcode) | ≤ 0.25 ms | 0.00068–0.00073 ms | **met** |
| Allocations after `new`: `apply`, `tick`, `state_hash`, `save_into`, `load`, `copy_from`, `InputMerger` | 0 | 0 | **met** |
| Allocations after `new`: `Sim::step` + `write_snapshot` (native build, 600 frames) | 0 | 0 | **met** |
| wasm size, brotli | < 300 KB (hard cap 1 MB) | 35.9 KB (110.5 KB raw) | **met** |

No budget in the list above was missed.

**Not measured:** the mobile budgets (tick ≤ 8 ms, snapshot ≤ 2.5 ms: no device), the TypeScript unit budgets (client.md §14 T6;
browser budgets are in the last section), and the room step and 16-tick reconcile
budgets of server.md (they need `rb_game_room` and `rb_sim_netcode`, outside this ticket).

The wasm includes M5's online sim (`NetSim`, feature `net`), which this ticket does not test or time. Before M5 it
was 22.6 KB brotli.

## Baselines without a budget

| Bench (native) | Median |
|---|---|
| `save_into_50k` | 0.28 ms |
| `load_50k` (validate, then store) | 0.34 ms |
| `copy_from_50k` | 28 µs |
| `snapshot_write_50k_all_visible` | 54 µs |
| `snapshot_write_50k_culled` | 108–128 µs between runs |

In both builds the culled snapshot is slower than the all-visible one, although it marks fewer slots visible
(about 7 000 against 50 000). The cause was not profiled. It is far inside the budget.

## Bench gate

`scripts/bench-gate.mjs`, the last step of `pnpm gates:game`, runs the benches above and fails when a median (or the
brotli size) is over its `max` in `apps/rust-api/bench-gate.json`, when a bench has no limit, or when a limit has no
bench. `max` is about 2× the recorded baseline and never above the budget: most budgets are more than 10× above today's
numbers, so a gate at the budget would miss a large regression. `state_hash_50k` is the exception: its `max` is the
1 ms budget, a little under 2× its baseline.

The limits are absolute times from the reference machine. A slower machine or a heavily loaded one can fail the gate
without a code change.

## Rerun

```sh
pnpm gates:game                       # checks, tests, wasm build, hash check, bench gate
pnpm --filter rust-api build:wasm
node scripts/check-wasm-hash.mjs      # native ↔ wasm state hash
node scripts/bench-gate.mjs           # benches + limits
node scripts/bench-wasm.mjs           # wasm timings with p99
```

`pnpm gates:game` needs `pnpm install`, the `wasm32-unknown-unknown` target and the pinned `wasm-bindgen-cli`
(`build-wasm.mjs` prints the install line).

## Browser: client budgets (T7, T8)

Browser measurements of the client against the desktop budgets of `docs/specs/client.md` §0.2 (tickets T7 and
T8 of §14), taken 2026-11-27 on `main` at `b099b26` plus the renderer upload and allocation follow-up, at 50,000
decorative entities, 60 Hz ticks, offline (`?online` was not tested). "Before" means `main` before the follow-up. The frame tables are from the run before the branch was rebased onto
`cda019e` (#15–#18); the smoke tests, the full perf suite and the headless uncapped runs passed again after the
rebase, and the ranges in the budget table and under "Allocations" cover that run too.

### Machine

| | |
|---|---|
| Machine | Mac mini (Mac16,10), Apple M4: 10-core CPU (4P + 6E), 10-core GPU (Metal 4), 16 GB |
| Display | 4K panel at "looks like 1920×1080", 60 Hz |
| OS | macOS 26.1 (25B78) |
| Browser | Google Chrome 158.0.8127.38, ANGLE Metal |
| Toolchain | Node 24.14.1, pnpm 10.34.8, `@playwright/test` 1.65 |

One fast desktop machine. Mobile budgets, other GPUs, other browsers and GPU time are **not measured**.

### How to rerun

```sh
pnpm install && pnpm generate && pnpm --filter web build
pnpm --filter web test:e2e    # smoke: tiers × renderers, hidden tab (about 2 min)
pnpm --filter web test:perf   # frames, heap, wasm, mobile viewports, start-up (about 20 min); keep the machine idle
```

Both use the installed Google Chrome and start `preview` (:4173, isolated: tiers A, D) and
`preview:noisolation` (:4174: tier B). `hidden.spec.ts` opens a headed Chrome window (`CHROME_PATH` if it is not
in the default place). Frame runs write `apps/web/test-results-perf/*.json`. Their variants:
`HEADED=1`, `DPR=2`, `UNCAPPED=1` (no vsync), e.g. `HEADED=1 DPR=2 pnpm --filter web test:perf perf.spec`.
`heap.spec.ts` fails a renderer that allocates more per frame than its ceiling ⁵. `ALLOC_TOP=30` prints more allocators; run `pnpm --filter web exec vite build --minify false` and then
`pnpm --filter web exec playwright test --project=perf heap` for readable names.

### Budgets

| Budget (desktop) | Limit | Result | Verdict |
|---|---|---|---|
| FPS | ≥ 60 | 59.9–60.1 at vsync, all tiers and renderers ⁶ | **met** |
| Main thread per frame, p95 | ≤ 6 ms | worst 3.50 ms (D, 3D WebGPU); worst single frame 26.9 ms, once ⁷ | **met** |
| No tearing | 0 | `torn` 0 and `tornDraws` 0 in every run | **met** |
| `World::tick` in wasm | ≤ 3 ms | p95 0.080 ms (max 0.93) ¹ | **met** |
| `write_snapshot` | ≤ 1 ms | p95 0.115 ms (max 0.41) ¹ | **met** |
| Worker JS per tick | ≤ 0.6 ms | not separable: the engine times the whole tick | **not measured** |
| Worker total per tick | ≤ 5 ms | tier A avg 0.17–1.45 ms, max 6.0 ms (7.0 ms in one headed uncapped run); tier B max 10.0 ms in one run after the rebase | **met** on average; single ticks over in some runs |
| Main: acquire, p95 | ≤ 0.05 ms | A ≤ 0.02 ms; B mean 0.03–0.05 ms (p95 reads 0.1, one timer step) ² | **met** (A); B at the limit |
| Main: instance upload, p95, 3D | ≤ 1 ms | 0.05–0.83 ms ³ | **met** |
| Main: instance upload, p95, 2D | ≤ 1 ms | 0.05–0.64 ms; longest single upload 1.34 ms before the rebase (before: p95 0.14–1.44 ms) ⁴ | **met** |
| Main: render submit, p95, three.js | ≤ 4 ms | ≤ 3.27 ms, vsync and uncapped (before: uncapped WebGL2 4.8–5.2 ms) | **met** |
| Main: render submit, p95, PixiJS | ≤ 3 ms | ≤ 0.95 ms | **met** |
| Main: input + camera + HUD | ≤ 0.3 ms (HUD frame ≤ 1 ms) | p95 ≤ 0.2 ms; single frames up to 2.5 ms | **met** at p95 |
| Draw calls, three.js | ≤ 12 (plan 8) | 8 (before: 9) | **met** |
| Draw calls, PixiJS | ≤ 8 | 4 | **met** |
| Allocations per frame, tiers A and D | 0 | 435–835 B in 3D (before 3.6–4.1 KB), 300–370 B in 2D (before 1.3–1.4 KB) ⁵ | **missed** |
| Heap after GC, 60 s (T8) | no growth trend | +59 to +84 KB per run, flattening; slope 54–79 KB/min | **met** |
| First frame (T7) | < 3 s, no console errors | 62–97 ms, all tiers × renderers | **met** |
| wasm size, brotli | < 300 KB (cap 1 MB) | 41.7 KB (128.0 KB raw; includes the online sim) | **met** |

The engine's own share (§8.6) has no separate mark; its steps are inside "acquire" and the total.

1. `wasm.spec.ts`: the built module stepped 3,000 times in a hot loop on the page's thread, seed 1, 7 bots, no
   player input, cull rect at ±30 and whole-arena. In the real worker, which sleeps between ticks, a whole tick
   (wasm, slot copy, events) takes longer than these two calls add up to: see "worker total".
2. A page without cross-origin isolation gets a 100 µs timer, so tier B times are coarse. In tier D "acquire"
   includes the sim tick (p95 1.4–1.7 ms) and is not comparable with this budget.
3. three.js uploads to the GPU inside `render`, so its upload number is the copy into the attribute arrays and
   the GL/WebGPU transfer is part of render submit. The transfer fell from about 3.15 MB and 30 calls per frame to
   about 1.6 MB and 19 calls (counted at `bufferSubData` / `writeBuffer`, 50k): three re-uploads
   `DynamicDrawUsage` attributes on every render, and the instance attributes now use `StreamDrawUsage`.
4. PixiJS uploads synchronously, so its number includes `bufferSubData` of about 1.6 MB per tick. It was not
   buffer re-creation, resizing or a texture upload: a steady frame calls no `bufferData` or `texImage2D`. Two
   things were found. The 1.6 MB was copied twice on the main thread (into Pixi's array, then into GL); the second
   renderer change removes the first copy. And identical runs differ about threefold: in slow runs a fixed
   100,000-step loop also took 0.28–0.30 ms instead of 0.1 ms, so the mostly idle main thread itself ran slower
   (core placement or clock speed is the likely reason, not verified; the match was not exact). The fix does not
   remove that spread; it keeps the slow case well under the budget. The 0.05–0.64 ms range includes both kinds
   of run.
5. See "Allocations" below.
6. Vsync, headless and headed. A temporary counter showed that neither renderer skipped a draw at vsync
   (12 runs of 10 s: 3 renderers × 2 zooms, headless and headed).
7. One A 3D WebGL2 arena run had one 26.9 ms `draw`. Apart from it the worst frame was 10.3 ms (B, WebGL2),
   11.5 ms in the uncapped runs. Headless WebGL2 also sometimes misses one 60 Hz frame in a 20 s run while the
   main thread's longest frame is under 3 ms: arena runs, 3 of 11 with the GPU queue bound and 3 of 11 without
   it; 0 of 3 on `main` before the follow-up, too few to compare. Not diagnosed.

### Allocations

CDP `HeapProfiler`, 20 s after 80 s of warm-up, collected objects included, 1 KB sampling. `heap.spec.ts` fails a
run above the ceiling. The numbers, what was removed and what is left are in
"2D allocation pass" (2D) and "Front-end performance pass" (3D) below. The T8 follow-up on 2026-11-27 had brought 3D from 8.6–9.0 KB to 3.7–4.0 KB
(`docs/decisions.md`, "Renderer upload and allocation").

### Frames

Headless Chrome, 1920×1080, DPR 1, vsync, 5 s warm-up then 20 s walking and firing. "play" is the game camera
(`zoom=28`, about 10–16k entities visible); "arena" shows all 50k (`zoom=220`). Times in ms; "total" is the
engine's whole rAF callback, "busy" is Chrome's main-thread task time per frame.

| Run | FPS | total p50 / p95 | busy | upload p95 | submit p95 | calls |
|---|---|---|---|---|---|---|
| A 3D WebGPU play | 59.9 | 0.95 / 1.82 | 1.19 | 0.21 | 1.77 | 8 |
| A 3D WebGPU arena | 60.1 | 0.62 / 1.15 | 0.93 | 0.11 | 1.10 | 8 |
| A 3D WebGL2 play | 60.0 | 0.30 / 0.40 | 0.44 | 0.11 | 0.37 | 8 |
| A 3D WebGL2 arena | 59.9 | 0.27 / 0.41 | 0.54 | 0.09 | 0.37 | 8 |
| A 2D play | 60.1 | 0.60 / 0.95 | 1.06 | 0.56 | 0.87 | 4 |
| A 2D arena | 60.0 | 0.63 / 0.97 | 1.13 | 0.57 | 0.89 | 4 |
| B 3D WebGPU play | 60.0 | 1.80 / 2.80 | 2.04 | 0.30 | 2.60 | 8 |
| B 3D WebGL2 play | 59.9 | 1.60 / 2.10 | 1.98 | 0.70 | 1.90 | 8 |
| B 2D play | 59.9 | 0.20 / 0.80 | 0.71 | 0.30 | 0.60 | 4 |
| D 3D WebGPU play | 60.0 | 1.08 / 3.50 | 1.48 | 0.13 | 1.95 | 8 |
| D 3D WebGL2 play | 60.0 | 0.91 / 2.19 | 1.34 | 0.22 | 0.89 | 8 |
| D 2D play | 60.0 | 1.39 / 2.19 | 1.79 | 0.30 | 0.58 | 4 |

Triangles: 745,698 in 3D, 100,528 in 2D. Dropped ticks, skipped snapshots and stale frames: 0 in every run of this
table (one B 2D run after the rebase had 3 stale frames). Times on this machine differ a lot between identical runs ⁴: another full run the same day, before the 3D
queue bound, had A-tier totals of 0.16–0.64 ms p95 and 2D upload p95 of 0.10 ms. Do not read small differences
between rows or against older results as effects of a change.

#### Headed and uncapped (tier A)

Total p50 / p95 in ms. "Uncapped" turns vsync and the frame rate limit off.

| View | headed DPR 1 | headed DPR 2 | headless uncapped: rAF/s, total | headed uncapped: rAF/s, total |
|---|---|---|---|---|
| 3D WebGPU play | 1.23 / 1.80 | 1.19 / 2.38 | 177, 0.07 / 1.82 | 169, 0.11 / 1.20 |
| 3D WebGPU arena | 1.81 / 2.32 | 1.09 / 1.99 | 170, 0.08 / 2.15 | 173, 0.10 / 1.17 |
| 3D WebGL2 play | 0.55 / 1.10 | 0.26 / 0.52 | 171, 0.10 / 1.36 | 174, 0.13 / 0.64 |
| 3D WebGL2 arena | 0.49 / 0.64 | 0.37 / 0.82 | 172, 0.11 / 1.46 | 172, 0.09 / 0.45 |
| 2D play | 0.18 / 0.30 | 0.25 / 0.47 | 179, 0.07 / 0.66 | 182, 0.03 / 0.20 |
| 2D arena | 0.23 / 0.35 | 0.22 / 0.38 | 188, 0.02 / 0.32 | 184, 0.07 / 0.25 |

Headed runs held 60 FPS with a longest frame gap of 18.7 ms.

**Uncapped stalls.** Without vsync nothing limited how far the page ran ahead of the GPU, and a GL or WebGPU call
then blocked the main thread while the queue drained: up to about 1 s in 2D (`bufferSubData`; reading a pixel back
every frame or dropping the uploads also removed the stalls, orphaning the buffer did not). 3D did not stall
before the follow-up (longest gap 14–18 ms), because its heavier frame throttled itself; with that cost removed it
blocked for 0.22–0.82 s until it got the same bound. Now both renderers skip a draw while the GPU is more than two
draws behind (`gpu-queue.ts`). In 30 uncapped runs with the bound (headless and headed) the longest frame gap was
25.1 ms; in the 24 of them that time the main thread, its longest frame was 4.6 ms, apart from two of about 11 ms.

The price: uncapped rAF/s is no longer a measure of rendering headroom. It counts callbacks whose draw was
skipped (about a quarter), and it is lower than before in 3D (WebGPU 676–749 and WebGL2 296–309 before; 169–189
for all renderers now). The 99th percentile gap is about 24 ms; why headless and headed Chrome wait that long
after some frames was not established.

### Tiers and hidden tab (T7)

- Tiers A (worker + `SharedArrayBuffer`), B (page without COOP/COEP, transferred buffers) and D (`?tier=D`) run
  with 3D WebGPU, 3D WebGL2 and 2D: they tick at 60 Hz, take keyboard input and report no console errors.
- Hidden tab, really hidden by Chrome (tier A, 30 Hz): no tick during 6 s hidden, about one second of ticks in
  the first second back (no catch-up), RESYNC frames seen, no new dropped ticks, `torn` 0.
- Tiers B and D have the hidden-tab check only with `document.hidden` overridden (rAF keeps running).

## Browser: 2D allocation pass (2026-11-29)

Before = this change with pixi.js unpatched (an alias to the unpatched package, same app code); after = this
change. Both were measured in one session on one machine: MacBook Pro (Mac14,7), Apple M2 (4P + 4E), 16 GB,
macOS 26.2, Google Chrome 158.0.8127.88 (headless, ANGLE Metal), Node 24.22.1, shared developer machine (load
average 3.5–4). This is another machine than the pass below, so compare only within this section.

### Allocations (`heap.spec.ts`, 50k, minified build)

| Bytes per frame | Before | After | Ceiling now |
|---|---|---|---|
| A / D 2D | 1,313 / 1,373 (fails the new ceiling) | **302 / 369** (310 / 360) | 450 |
| A / D 3D WebGL2 (not changed) | — | 434 / 506 | 700 |
| A / D 3D WebGPU (not changed) | — | 692 / 793 | 1,000 |

The second "after" pair is a run of the final patch; the first ran before the last hunk (it clears the references
a popped render-target entry keeps, which allocates nothing). Heap after a forced GC over 60 s: a slope of +38 to
+67 KB per minute in all six runs (limit 1 MB).

**What was removed** is in `patches/pixi.js@8.23.0.patch`, found the same way as three's (unminified build,
`ALLOC_STACK`, then `--no-turbo-inlining --no-maglev-inlining`):

| In PixiJS 8.23, B/frame (unminified, tier A, before: 1,328 in all) | Cause |
|---|---|
| `GlobalUniformSystem.bind` ≈ 420 | a uniform group, a bind group and a data object (`Matrix`, `Point`) from pools per render group per frame. The two LIFO pools gave the pairs back swapped, so `BindGroup.setResource` added its `change` listener again every frame. Now one fixed pair per bind ordinal and one shared root object |
| `updateRenderGroupTransforms` ≈ 175 | `for…in` over the per-depth child lists, an `Object.create(null)` in dictionary mode, plus `Number(key)`. Now a sorted array of the depths in use |
| `RenderTargetSystem.push` ≈ 120 | a new stack entry and `Rectangle` per push. Now entries are kept and the frame copied into them |
| `startRenderPass` ≈ 70 | a `forEach` closure that captured `gl`, the layer, the mip level and `this`, so V8 made a context per pass |
| `_updateInstructionGCTick` ≈ 65 | a `for…of` iterator |
| mesh draw and render-group options ≈ 60 | object literals per draw (`GlMeshAdaptor.execute`) and per group (`RenderGroupPipe`, `RenderGroupSystem`). Now one per pipe, cleared after use |
| batcher upload ≈ 15–30 | `for…in` over a `{}` of batchers. Now an array per instruction set |

**Pixels:** unpatched and patched pixi.js, built from the same app code, drew **identical** canvases (0
differing pixels). Tier D 2D, `zoom` 28 and 220, `seed=7`, the page clock stepped 16 ms at a time with two real
frames between steps (so the GPU fence never skips a draw), 5 shots per run: start, frame 30, frame 90 while
moving and firing, frame 187, and after a resize to 900×700. Three runs of each build fell into two timelines
(set by when the harness started the clock, the same for both builds): every before/after pair in the same
timeline matched pixel for pixel, and runs of one build in different timelines differed by 25k–299k pixels.

**What is left**, tier A, B/frame (the "after" run above):

| What | 2D | Why it stays |
|---|---|---|
| our frame loop | ≈ 190 | engine `frame` 107, the app's `onFrame` 50, input `sample` 24, `acquire` 11: the same rows as in 3D ("our frame loop" below). Most likely numbers V8 boxes; **not verified** |
| `PixiRenderer.draw` | ≈ 40 | the GPU fence (`fenceSync`, one `WebGLSync` per frame, `gpu-queue.ts`) and timers |
| PixiJS | ≈ 35 | `prerender` 11, `updateUniformGroup`'s native call 9, `_update` (called from an event `emit`) 9, `_tick` 4 |
| no script frame | 33 | the browser's own |
| **total** | **302** | |

So PixiJS's share fell from about 1,000 to about 35 bytes; the rest is the same per-frame cost as 3D.

### Frames (`perf.spec.ts`, 1920×1080, DPR 1, 50k, 20 s)

Main-thread total per rAF in ms, and busy ms per frame. Every run held 59.9–60 FPS with 4 draw calls, no dropped
tick or torn read.

| Run | p50 / p95 before | p50 / p95 after | busy before → after |
|---|---|---|---|
| A 2D play | 0.60 / 1.17 | 0.57 / 1.02 | 1.22 → 1.20 |
| A 2D arena | 0.69 / 0.95 | 0.61 / 0.86 | 1.38 → 1.22 |
| B 2D play | 0.70 / 1.00 | 0.60 / 0.90 | 1.17 → 1.20 |
| D 2D play | 1.75 / 2.71 | 1.77 / 2.80 | 2.34 → 2.35 |

One run each. The differences are inside the run-to-run noise on this machine; no frame-time gain is claimed.
Garbage collections were not counted for 2D.

## Browser: front-end performance pass (2026-11-28)

Before = `main` at `a3cb13d`; after = this change. Both were measured in one session on one machine: Mac mini
M4 (16 GB), macOS 15.5, Google Chrome 157.0.8103.81 (headless, ANGLE Metal), Node 24.22.1, shared developer machine
(load average 1.5–4.5). These are not comparable with the T7/T8 tables above (another Chrome and OS version).

### 3D allocations (`heap.spec.ts`, 50k)

| Bytes per frame | Before | After | Ceiling now |
|---|---|---|---|
| A / D 3D WebGL2 | 3,955 / 4,057 | **437 / 534** | 700 |
| A / D 3D WebGPU | 3,893 / 3,623 | **715 / 835** | 1,000 |
| A / D 2D (not changed here) | 1,337 / 1,376 | 1,302 / 1,426 | 450 since the 2D pass above |

A second run of the same renderer code read 435 / 551 (WebGL2) and 690 / 808 (WebGPU). Heap after a forced GC over
60 s: a slope of +38 to +71 KB per minute, before and after (limit 1 MB).

**Garbage collections** on the page's main thread, tier A, 120 s of play after 40 s (Chrome trace, `MinorGC` and
`MajorGC` events):

| 3D | Minor GCs before → after | Major GCs before → after | All GC time in the 120 s | Longest pause |
|---|---|---|---|---|
| WebGL2 | 28 → 3 | 1 → 1 | 17.7 → 5.0 ms | 1.4 → 2.2 ms |
| WebGPU | 26 → 5 | **26 → 4** | 61.3 → 11.5 ms | 2.5 → 1.7 ms |

So GC still runs in steady state, far less often. Zero is not reached. (One run each; the one major GC on WebGL2
was the longest pause both times.)

**What was removed** is in `patches/three@0.187.0.patch`, found with `heap.spec.ts` on an unminified build,
`ALLOC_STACK`, and `--js-flags="--no-turbo-inlining --no-maglev-inlining"` (which charges each allocation to the
function that makes it):

| In three r187, B/frame (unminified, 40 s warm-up, WebGL2) | Cause |
|---|---|
| `Attributes.update` ≈ 1,300 | the dispose closure of its first-time branch captured the parameter, so V8 made a context on **every** call |
| `bindBufferBase` ≈ 500 | a `` `${target}-${index}` `` string per uniform buffer per draw |
| frustum ≈ 250 | rebuilt every render, with every mesh `frustumCulled = false` |
| cache keys ≈ 200 | the same five numbers hashed again into a new boxed number; a list emptied with `length = 0` |
| uniform update ranges ≈ 270 | `Set.clear()` and `length = 0` free storage that the next frame allocates again |
| render contexts, timestamp ids ≈ 270 | strings built per pass, timestamps off |
| render lists, node lookups, fog and background closures, WebGPU pass state | the same patterns, tens of bytes each (WebGPU's per-pass state object and its draws: about 200) |
| per-object loops ≈ 1,400 online, 20 s after start | `for…of` iterator objects; now indexed |

**Pixels:** patched and unpatched three, built from the same app code, drew **identical** canvases (0 differing
pixels) in 16 comparisons: WebGL2 and WebGPU, `zoom` 28 and 220, tier D stepped to the same tick (90 single ticks
with a draw between, a 301-tick jump, 31 more, then a resize).

**What is left**, tier A, B/frame (sums of the profile's functions; "after" run above):

| What | WebGL2 | WebGPU | Why it stays |
|---|---|---|---|
| GPU fence (`gpu-queue.ts`) | no measurable cost | ≈ 215 (`draw` + `then`) | one `onSubmittedWorkDone` promise and its reaction per frame. Without it the uncapped page stalled up to 0.8 s. A build without the fence (80 s warm-up) went from 683 to 517 B on WebGPU, so about 170 of the row is the fence itself; WebGL2 did not change (418 → 435) |
| WebGPU per-frame objects | — | ≈ 150 | `beginRender`, the pass descriptor, `finishRender`: the API hands out new texture, view, encoder, pass and command-buffer objects every frame |
| our frame loop | ≈ 210 | ≈ 205 | engine `frame` and the app's `onFrame` (75–95 each), input sample, `acquire`, frame stats. The source makes no object, array, string or closure per frame there. Most likely numbers V8 boxes; **not verified** (the profile has no object types) |
| `ThreeRenderer.draw` itself | ≈ 80 | (in the fence row) | as above: timers and numbers |
| three r187 | ≈ 115 | ≈ 110 | `_getFrameBufferTarget`, the GL clear, `writeBuffer`'s caller, the node frame's clock, background update, `_renderScene`: 10–35 each |
| no script frame | 30 | 38 | the browser's own, charged to no function |
| **total** | **437** | **715** | |

A 240 s warm-up did not lower the totals (WebGL2 459, WebGPU 746), so what is left is not only code V8 has not
optimized yet.

### Online play path (`netheap.spec.ts`, one page against a real `bins/game` node, 1 player, 20 s warm-up)

Unminified builds. Tier D runs the socket and `NetSim` on the page, so it shows the receive path; tier A shows what
the page itself does (the worker's heap is not profiled).

| Run | B/frame before → after | Main-thread ms/frame before → after |
|---|---|---|
| A 3D WebGL2 | 4,243 → **672** | 0.23 → 0.11 |
| D 3D WebGL2 | 4,767 → **972** | 0.36 → 0.28 |
| A 2D | 1,644 → 1,486 | 0.21 → 0.14 |
| D 2D | 2,086 → 1,831 | 0.14 → 0.19 |

Busy time at this size is noisy (a second run: 0.11, 0.21, 0.32, 0.25). DOM writes: only the net panel's text, 39–40 in
10 s (its 4 Hz update), before and after; the HUD wrote nothing while nothing changed.

- **Receive path:** the one allocation of ours per message is the `Uint8Array` that copies the socket's
  `ArrayBuffer` into the wasm inbox; there is no other way to copy it. The outbox now reuses one view per message
  position and length (it made a view and a `subarray` per send, about 60–110 B/frame), and the stats `DataView` is
  kept. `ws.onmessage` still shows 140–175 B/frame in tier D; that includes the view and the calls inlined into it.
- **The wasm boundary** passes only numbers (the wasm-bindgen glue returns no array or object from these calls).
- **Net panel:** its graph is redrawn at 1 Hz instead of 4 Hz (`line`: 140–190 → 33–40 B/frame). Its text is
  still built at 4 Hz (`update`, `join`, about 100 B/frame), and `report` copies the stats object for its listener
  at 4 Hz (about 75–95 B/frame).
- **Input:** `pointermove` no longer calls `getBoundingClientRect` (a new rect per event).

### Frames (`perf.spec.ts`, 1920×1080, DPR 1, 50k, 20 s)

Main-thread total per rAF, ms. Every run before and after held 59.9–60 FPS with 8 (3D) or 4 (2D) draw calls.

| Run | p95 / p99 before | p95 / p99 after | busy ms/frame |
|---|---|---|---|
| A 3D WebGPU play | 2.83 / 4.14 | 2.77 / 3.00 | 3.01 → 2.81 |
| A 3D WebGPU arena | 4.33 / 4.63 | 3.99 / 4.63 | 3.60 → 2.98 |
| A 3D WebGL2 play | 2.39 / 2.62 | 1.33 / 1.46 | 2.23 → 1.73 |
| A 3D WebGL2 arena | 1.60 / 1.98 | 1.39 / 1.88 | 1.78 → 1.74 |
| A 2D play | 1.29 / 1.65 | 1.29 / 1.49 | 1.53 → 1.49 |
| A 2D arena | 1.46 / 1.69 | 1.01 / 1.18 | 1.46 → 1.34 |
| B 3D WebGPU play | 3.90 / 4.50 | 4.20 / 4.80 | 3.30 → 3.20 |
| B 3D WebGL2 play | 2.40 / 2.60 | 1.90 / 2.10 | 2.37 → 2.33 |
| B 2D play | 0.80 / 1.00 | 1.20 / 1.30 | 1.36 → 1.66 |
| D 3D WebGPU play | 4.21 / 4.47 | 4.09 / 4.38 | 2.96 → 3.26 |
| D 3D WebGL2 play | 2.81 / 3.03 | 2.94 / 3.13 | 2.99 → 2.87 |
| D 2D play | 2.42 / 2.55 | 2.41 / 2.60 | 2.76 → 2.64 |

No dropped tick, torn read or frame gap p99 over 16.8 ms. The longest single frame after the change was 16.1 ms,
once (D 2D). All p95 and p99 values are inside the 6 ms budget. **No frame-time gain or loss is claimed from this
table**, because of the next point.

#### Two upload speeds

The instance upload has a fast and a slow mode (p95 about 0.4 and about 1.0 ms), and a whole 20 s run stays in one.
It moves the total and busy time with it, in 2D and 3D, before and after. A second full run of the same renderer
code had A 3D WebGL2 arena at 2.29 / 2.44 (upload p95 1.05) where this table has 1.39 / 1.88 (0.39).

Which mode a run gets depends on when the sim's first tick falls relative to the display's frames. Start-up order
sets that, so one build can look steadily better or worse: in `perf.spec`, B 2D stayed in the slow mode after this
change (p50 0.9–1.2 ms in all of 8 alternated or repeated runs; before 0.6–0.9) while A 2D leaned to the fast one.
Check: tier B 2D with the worker's start held back by 0, 3, 6, 9, 12 and 15 ms, twice each. **Both builds reached
both modes.** Total p50 ranged over 0.6–1.0 ms before and 0.7–1.1 ms after, mean 0.81 and 0.85 ms; at 12 ms in one
pass the new build was the fast one (0.7 against 1.0). A real display and network set that offset by chance.

### Mobile viewports (`mobile.spec.ts`: emulated size, DPR and touch on the same desktop GPU)

| Device (CSS size @ DPR) | Canvas before → after | 3D WebGL2 p95 / p99 ms | 2D p95 / p99 ms |
|---|---|---|---|
| Phone 844×390 @3 | 1.32 → 1.32 MP | 0.87 / 0.99 → 0.79 / 0.88 | 0.55 / 0.63 → 0.50 / 0.56 |
| Large phone 932×430 @3 | 1.60 → 1.60 MP | 1.29 / 1.67 → 0.82 / 0.90 | 0.56 / 0.69 → 0.51 / 0.60 |
| Tablet 1366×1024 @2 | **5.60 → 2.07 MP** (DPR 2 → 1.22) | 1.51 / 1.80 → 0.88 / 0.97 | 0.55 / 0.63 → 0.50 / 0.59 |

All at 60 FPS, frame gap p99 16.67 ms. The tablet draws 63 % fewer pixels. The frame times do not show what that
saves: they are main-thread times on an M4, and they move between runs without a canvas change (the large phone's
3D p95 fell as much as the tablet's, at the same 1.60 MP). **Not measured:** any phone or tablet CPU or GPU. Chrome's CPU throttle was not used: it pauses
the thread in slices, so most sub-millisecond measures miss it.

### Start-up (`startup.spec.ts`: cold cache, brotli; median of 5)

"Mobile link" is 80 ms latency and a shared 10 Mbit/s on every response, the worker's included.

| Renderer | First frame, local: before → after | First frame, mobile link: before → after | JS KB raw / brotli |
|---|---|---|---|
| 2D | 104 → 75 ms | **872 → 573 ms** | 547 / 151 → 549 / 151 |
| 3D WebGL2 | 102 → 71 ms | **856 → 607 ms** | 890 / 225 → 894 / 227 |
| 3D WebGPU | 106 → 97 ms | **857 → 578 ms** | 890 / 225 → 894 / 227 |

- The wasm is 129 KB (47 KB brotli at this server's quality), unchanged.
- **Gain:** the renderer's chunk, the sim worker and wasm, and the GPU set-up now start side by side.
- Running only `renderer.init` after the sim was also tried: first frame on the mobile link 677 (2D), 592 (WebGL2)
  and 624 ms (WebGPU), so it was not kept.
- The WebGPU test frame (below) costs time on WebGPU: local first frame 97 ms against 71 ms for WebGL2.
- **Renderer chunks were already lazy:** a 2D page requests no three.js file and a 3D page no PixiJS file
  (request lists in `test-results-perf/startup-*.json`). three is 614 + 192 KB raw, PixiJS 399 + 65 KB.

### 3D on WebKit (the blank 3D view on iPhone)

- Playwright WebKit 27.2 on macOS 15.5 has no `navigator.gpu`, so the iOS failure **was not reproduced** and its
  cause is not known.
- With the new default (WebKit → WebGL2) that WebKit, in an iPhone 14 landscape viewport, drew the full 3D scene
  with HUD and sticks, no console errors; `?backend=webgpu` also ended on WebGL2 there.
- The fallback is covered in Chrome by two smoke tests: WebGPU whose draws do nothing, and WebGPU whose pipelines
  are invalid. Both end on WebGL2 with a console warning.
- **Not checked on an iPhone or in Safari.**

### Rerun

```sh
pnpm install && pnpm generate && pnpm --filter web build
cd apps/web
pnpm exec playwright test --project=perf heap          # allocations, 10 min
pnpm exec playwright test --project=perf perf.spec     # frames, 5 min
pnpm exec playwright test --project=perf mobile.spec startup.spec   # 3 min; DIST=<dir> times another build
pnpm test:e2e                                          # smoke, with the WebGPU fallback

# Names in profiles: build unminified first. ALLOC_TOP=30, ALLOC_STACK=3 (callers).
pnpm exec vite build --minify false

# Online path: a game node in dev-directory mode is enough (net-stack.ts signs the ticket and stands in for the API).
(cd ../rust-api && cargo build --release -p rb_bin_game && \
  GAME_SERVER_ID=perf-node GAME_TICKET_KEYS=250:6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw= GAME_DIRECTORY=dev \
  GAME_BIND=127.0.0.1:47200 GAME_ADMIN_BIND=127.0.0.1:47201 GAME_PUBLIC_URL=ws://localhost:47200/play \
  GAME_ALLOWED_ORIGINS=http://localhost:4173 ./target/release/rb_bin_game)
ONLINE_GAME=ws://localhost:47200/play pnpm exec playwright test --project=online netheap
```

Stop the node before timing anything else: on macOS its shard spins between ticks (about half a core). The ticket
key is a fixed test key (`e2e/net-stack.ts`); never list it on a deployed node.

## Server: netcode, room, shard and load (server.md §8, §10)

Same machine as the reference run (Apple M4, macOS 15.5, shared, load average about 2), cargo profile `release`
for `bins/game` and the loadbot, `game-release` for the tests and criterion. Run on 2026-11-27 for this ticket. The
numbers are single runs unless a range is shown.

### macOS timer caveat

macOS coalesces the shard's sleep timers: with the default `GAME_SPIN_US` (250 µs) the 40-room relay run had
lateness p99 984 µs (spec: ≤ 100 µs) while step and publish stayed far under budget. The shard thread now asks for
the top QoS class on macOS (commit a63e193), which was not enough on its own. All load numbers below therefore run
with `GAME_SPIN_US=6000` (the shard spins the last 6 ms before a deadline, which is about one core per shard). Linux
with the default spin is the reference platform for lateness and was not run here. L4 (`tc netem`) needs Linux and
was not run.

### Budgets (§8)

| Item (8p @ 60 Hz relay unless noted) | Limit | Measured | Result |
|---|---|---|---|
| Room `step` p99 | ≤ 0.4 ms | 4 µs (L1, 40 rooms); 9 µs (L3, 1 h); 3.6 µs (B2) | **met** |
| Room `publish` p99 | ≤ 40 µs | 7 µs (L1); 22 µs (L3); 2.4 µs (B2) | **met** |
| Tick lateness p99 / p99.9 | ≤ 100 / 500 µs | 7 µs p99 (L1, spin 6000); 1 / 2 µs (L3 last window); 984 µs p99 without spin | **met** with spin, **missed** with the default spin on macOS |
| Rooms per core (stop rule) | 30–60, rated 40 | 280 stable (broke at 300 on lateness p99 672 µs) | **met** |
| Bandwidth down per client | ≤ 8 KB/s | 1.3 KB/s (L1); 1.11 KB/s (L3, from `game_bytes_out_total`) | **met** |
| Bandwidth up per client | ≤ 3 KB/s | 1.2 KB/s (L1) | **met** |
| Room out total | ≤ 64 KB/s | about 10 KB/s (8 × 1.3) | **met** |
| Steady-state RSS growth | 0 | 1 h, 40 rooms: RSS swings 38–101 MB with matches starting and ending, no trend (first 10 min 38–101 MB, last 10 min 42–98 MB) | **met** |
| Ticks dropped | 0 (stop rule) | 0 in every run at or under the stable room count | **met** |
| Client predict step / full-window rollback | ≤ 0.25 ms / ≤ 4 ms | `Predictor::reconcile` 12 µs native for 16 ticks, 40 µs for 48 (the window cap, B1); in the browser the worst rollback was 7 ticks with no long frame | **met** (native) |
| arena8-sync (8p @ 30 Hz) at most the relay costs | ≤ relay | publish p99 32 vs 7 µs, 220 vs 280 stable rooms, down 2.8 vs 1.3 KB/s | **missed** (see below) |
| 100p @ 20 Hz encode (B3, synthetic crowd) | 2–5 ms, ≤ 50 µs/client | 810 µs per tick, 8.1 µs/client | **met** |
| 100p bytes per client per tick | ≤ 600 B budget | 598 B | **met** |
| 100p down per client | ≤ 12 KB/s | 598 B × 20 = 12.0 KB/s | **met** (at the limit, by design of the budget) |
| Ticket verify / admission | ≤ 60 / 200 µs | not timed | not measured |
| Server memory per room | ≤ 256 KiB | not isolated (whole node: 38–101 MB for 40 rooms and 320 sockets) | not measured |
| Input → confirmed at client | RTT + ≤ 1 tick | not timed | not measured |

**Sync costs more than relay.** The state-sync path encodes per client (interest, priorities, deltas) where relay
copies the same tick blocks to everyone, so on the same 8-player world it publishes about 4× slower and holds fewer
rooms. The relay-cost rule of §8 is not met. It is still far inside every absolute budget (step + publish p99 40 µs
against 0.5 ms). §8 now states the measured cost instead of the rule (docs/decisions.md).

### Load runs (loadbot, `bins/game` on one shard, dev directory)

| Run | Mode | Rooms (bots) | Time | Stable | step / publish / lateness p99 | Client RTT p50 / p99 | Down / up per client | Errors |
|---|---|---|---|---|---|---|---|---|
| L1 | arena8 relay | 40 (320) | 60 s | 40 | 4 / 7 / 7 µs | 141 / 313 µs | 1.3 / 1.2 KB/s | 0 desyncs, resyncs, disconnects, drops |
| L1 ramp | arena8 relay | to 300 | 150 s | 280 | 9 / 14 / 432 µs at 280; broke at 300 on lateness 672 µs | 2.0 / 50.7 ms | 1.3 / 1.3 KB/s | 196 outbox drops near the break |
| L2 | arena8-sync | 40 (320) | 60 s | 40 | 8 / 32 / 32 µs | 149 / 309 µs | 2.8 / 0.6 KB/s | 0; frame gap p99 33.5 ms (30 Hz) |
| L2 ramp | arena8-sync | to 240 | 120 s | 220 | 5 / 22 / 70 µs at 220; broke at 240 on lateness 535 µs | 3.9 / 11.3 ms | 2.9 / 0.6 KB/s | 0 |
| L3 | arena8 relay | 40 (320) | 10 min | 40 | — | 130 µs / 1.0 ms | 1.2 / 1.2 KB/s | 0 |
| L3 1 h | arena8 relay, `--rematch` | 40 (320 + 4 verify) | 3 630 s | 40 | 9 / 22 / 13 µs | 142 µs / 2.3 ms | 1.11 KB/s down (server count) | 0 desyncs, resyncs, dropped ticks, kicks; 10 bot disconnects, 1 164 outbox drops (below) |

- The verify bots (`--verify-bots 4`) run the real `ClientSession` with prediction and compare the server's hash
  every 30 ticks: 0 desyncs in every run. In the 1 h soak the rooms played about 470 full matches (3 760 bot
  match ends with `--rematch`).
- **L3 1 h disconnects:** 10 of about 3 800 bot sessions closed without a `MatchEnded` the bot had seen. The server
  logged no kick, panic or reject. The likely cause, not verified, is the outbox drops at the shared machine's load
  peaks: a dropped `MatchEvent::Ended` frame makes the bot count the following close as a disconnect.
- The 1 h report's `kbps` was wrong: the loadbot overwrote `joined_us` on each match while it summed the bytes. Fixed
  in this change (and the verify bot's `resyncs`); the downlink above comes from the server's byte counter.
- **L5 (allocator):** jemalloc against the system allocator on the relay ramp. System: 360 rooms stable (broke at 4
  dropped ticks). jemalloc: 200 and 281 in two runs. The spread between runs on this shared machine is larger than
  the difference, so there is no ranking. jemalloc returned memory after the ramp, the system allocator kept it.
  mimalloc is not wired (no feature in `bins/game`), so the spec's jemalloc vs mimalloc comparison was not run.

### Benches (B1–B3, criterion medians, in `bench-gate`)

| Bench | Median | Spec budget | Result |
|---|---|---|---|
| `encode_tick_block` | 37 ns | — | baseline |
| `write_relay_1` | 2.9 ns | — | baseline |
| `relay_decode_3` | 78 ns | ≤ 5 µs per message | **met** |
| `decode_input_3` | 5.6 ns | ≤ 5 µs io CPU per message | **met** |
| `delta_writer_1000` | 7.5 µs (7.5 ns/record) | — | baseline |
| `grid_rebuild_1000` | 2.75 µs | — | baseline |
| `select_top_64_of_1000` | 1.19 µs | — | baseline |
| `predictor_reconcile_16` | 12 µs | ≤ 4 ms | **met** |
| `predictor_reconcile_48` | 40 µs | ≤ 4 ms | **met** |
| `sync_encode_100p_tick` (B3) | 810 µs, 598 B/client | ≤ 5 ms | **met** |
| `room_tick_40_arena8` (B2) | 76 µs per tick for 40 rooms | — | baseline |
| `room_tick_40_sync8` (B2) | 317 µs per tick for 40 rooms | — | baseline |

B2 runs 40 rooms with real clients over the in-memory simulated network and times only the room:

| Mode | Per tick (40 rooms) | step p50 / p99 | publish p50 / p99 | Busy (of one core) | Frame | Outbox drops |
|---|---|---|---|---|---|---|
| arena8 | 76 µs | 750 / 3 583 ns | 1 000 / 2 417 ns | 0.48 % | 83 B | 0 |
| arena8-sync | 317 µs | 750 / 3 459 ns | 6 875 / 10 125 ns | 0.96 % | 130 B | 0 |

The B3 per-client state is about 27 KB (budget ≤ 4 MiB per room).

### Tests (T1–T10)

| Ticket | Where | Result |
|---|---|---|
| T1 netcode codec | `crates/sim/netcode/tests` (round trips, proptest, golden vectors, no-alloc) | pass |
| T2 fuzz | `apps/rust-api/fuzz` (5 targets, run locally; no workflow) | 60 s per target locally, 3–90 M runs each, no crash; coverage 111–541 edges |
| T3 room | `crates/game/room/tests` (jitter buffer, joins, resume, kicks, sim net + replay hashes, the #12 fixes, 100 ms) | pass |
| T4 shard | `crates/game/shard/tests` (order, stagger, catch-up, `catch_unwind`, effects retry, no-alloc after 17 start-up allocations) | pass |
| T5 ticket | `crates/game/ticket/tests` | pass |
| T6 host | `crates/game/app/tests` (two clients over ws, rejects, oversize, slow reader, busy/draining, kicks, rate limit, metrics) | pass |
| T7 matchmaking | `crates/modules/matchmaking/tests/flow.rs` on Postgres (`TEST_DATABASE_URL`) | 4 pass |
| T8 client netcode | `crates/sim/netcode` and `crates/game/room/tests/client_e2e.rs` | pass: lead settles within 2 s for ±200 ppm, 0–40 ms jitter, 20–200 ms RTT |
| T9 native ↔ wasm netcode | `scripts/check-wasm-hash.mjs` over `crates/game/room/tests/fixtures/net-replay.txt` | wasm = native over 358 stepping advances (305 rollbacks, a join mid-run), confirmed tick 357, 0 resyncs |
| T10 browsers | `apps/web/e2e/online.spec.ts` (`pnpm test:online`) | pass, below |

**T10, two Chrome contexts over the real stack** (API, Postgres, Redis directory, `bins/game`) with a TCP proxy that
holds every chunk 50 ms each way:

- Dev duel, page A on tier A and page B on tier B: both Running at 60 Hz in slots 0 and 1, RTT 99.9–100.1 ms, jitter
  0.6–0.7 ms, lead 1.7–2.7 ms against the 2 ms target. Over 6 s of movement: 361 frames per page, 5 rollbacks (29
  ticks, deepest 7), 0 stalls, 0 resyncs, **0 snaps** (frames where the own player jumps over 3× its step). Each page
  sees the other player move.
- Session resume: the proxy cuts page B's socket without a close frame. The page shows "reconnecting (1/4)", then
  Running on the same session; its tick keeps counting and page A never leaves Running. The 50 stalls happen during
  the outage (prediction capped at `max_predict`), none after. The lead reads −83 ms right after the resume (the
  room's window still covers the resent backlog) and 2.8 ms 3.5 s later.
- arena8-sync: two players form an arena after its 10 s wait. Header 30 Hz, 29.7–30.0 ticks/s, 0 resyncs.
- Not covered: the T10 "GC/allocation check over 10 s of play on the net path" (the socket and `NetSim` live in the
  worker, which Playwright's heap metrics do not reach).

### Bring up the online stack and rerun

```sh
# Postgres and Redis (Podman, named volumes)
podman run -d --name gb-test-pg -p 55432:5432 -v gb-test-pg:/var/lib/postgresql/data \
  -e POSTGRES_USER=user -e POSTGRES_PASSWORD=password -e POSTGRES_DB=stack postgres:17
podman run -d --name gb-test-redis -p 56379:6379 -v gb-test-redis:/data redis:7

cd apps/rust-api
# T7
TEST_DATABASE_URL='postgresql://user:password@localhost:55432/mm_test?sslmode=disable' \
  cargo test -p rb_mod_matchmaking --test flow

# API: .env.example plus DATABASE_URL/REDIS_URL above, PORT=47101, SMS_PROVIDER=stub, TRUST_PROXY_HOPS=1,
# CORS_ALLOWED_ORIGINS with http://localhost:4273 and :4274, MATCHMAKING_GAME_SERVERS=web-node and a
# MATCHMAKING_TICKET_KEY/KID pair; then `rb_bin_cli migrate up` and run target/debug/rb_bin_api with RUST_LOG=info
# writing to $API_LOG.
# Game node: the matching public key in GAME_TICKET_KEYS, GAME_SERVER_ID=web-node, GAME_DIRECTORY=redis,
# GAME_BIND=127.0.0.1:47200, GAME_PUBLIC_URL=ws://localhost:47200/play,
# GAME_ALLOWED_ORIGINS=http://localhost:4273,http://localhost:4274 (and GAME_SPIN_US=6000 on macOS).

cd ../web && pnpm build
E2E_ISOLATED_URL=http://localhost:4273 E2E_NOT_ISOLATED_URL=http://localhost:4274 \
  ONLINE_API=http://localhost:47101/v1 ONLINE_API_LOG=$API_LOG pnpm test:online

# Load (a node with GAME_DIRECTORY=dev, GAME_ALLOW_LOADBOT_KEYS=true and the loadbot kid in GAME_TICKET_KEYS)
cd ../rust-api && cargo build --release -p rb_bin_game -p rb_bin_loadbot
./target/release/rb_bin_loadbot --server ws://127.0.0.1:47000/play --admin http://127.0.0.1:47001/metrics \
  --server-id <id> --key <loadbot seed> --rooms 40 --duration 60s --verify-bots 4 --report l1.json
#   --scenario arena8-sync for L2 (node GAME_DEV_MODE to match), --ramp 2 --rooms 300 for the stop-rule ramp,
#   --duration 3630s --rematch for the soak

# Fuzz (nightly, cargo-fuzz)
cd fuzz && cargo +nightly fuzz run relay_reader corpus/relay_reader ../crates/sim/netcode/tests/golden \
  -- -max_total_time=300 -timeout=2
```

### Soak follow-up: disconnects, outbox drops, default spin (2026-11-28)

Follow-up to the L3 1 h soak above (10 bot disconnects, 1 164 outbox drops). Same stack as the load runs above: one
shard, 40 rooms × 8 bots + 4 verify bots, `--rematch`, seed 52. Every run here uses the **default config**: no
`GAME_SPIN_US`, which now defaults to 6000 µs on macOS (`DEFAULT_SPIN_US`, docs/decisions.md).

**Cause, found on the server side.**

- **Drops:** the session writers run on the `game-io` runtime, at the default thread priority. When other
  processes load the machine, the writers fall behind and the 4-frame outboxes fill, while the shard, at the top
  priority, keeps ticking. The original run shared the machine with builds and browser tests. Reproduced with 10
  CPU-bound processes (`yes`) beside the node. Fix: on macOS the `game-io` workers start at the top priority.
- **Disconnects:** the room sent `MatchEvent::Ended` after each tick's relay. With a writer freeing one slot per
  tick, the relay took the slot through the whole Ending phase, so `Ended` never went out before the room closed.
  No kick fired either, because each relay send reset the drop timer. The bot saw a close without `Ended` and
  counted a disconnect. Fix: `Ended` now goes right after the end tick's frame. Covered by test
  `ended_goes_out_through_a_slow_writer` (relay and sync).

| Run | Load beside the node | Build | Time | Outbox drops | Disconnects | Match ends | Lateness p99 | RTT p99 |
|---|---|---|---|---|---|---|---|---|
| S1 | none | before (spin 6000 by env) | 6 min | 0 | 0 | 320 | 3 µs | 0.30 ms |
| S2 | none | before (spin 6000 by env) | 30 min | 0 | 0 | 1 600 | 6 µs | 0.31 ms |
| S3 | 10 × `yes` | before (spin 6000 by env) | 7 min | **2 924** | 0 | 320 | 1 µs | 12.7 ms |
| S4 | 10 × `yes` | io priority, default spin | 7 min | **0** | 0 | 320 | 5 µs | 2.3 ms |
| **S5 soak** | none | final, default config | **25 min** (1 500 s) | **0** | **0** | 1 280 | 4 µs | 2.1 ms |

The `disconnect_reasons` field in each report was empty.

S5 in full:

- Server p99s: step 4 µs, publish 6 µs, lateness 4 µs.
- 0 ticks dropped, kicks, desyncs, resyncs, tick gaps, decode errors and rejects.
- RTT p50 121 µs, down 9.2 kbit/s per bot (1.15 KB/s).
- Node RSS between 33 and 93 MB, sampled every 30 s, with no upward trend: 57 MB at 30 s, 50 MB at the end.

S3 did not show the disconnect: a single 7 min run has 320 match ends, against 10 in 3 760 for the 1 h run. The
unit test reproduces it every time.

**Default spin.** macOS lateness p99 is now 1–5 µs (S4, S5 and three 60–90 s runs) with no env setting, against 984 µs before with the old
250 µs default. The budget is ≤ 100 µs, so it is **met**. Linux keeps 250 µs.

**Not explained: drops at teardown.** The server's raw counter rises by a few dozen in the second when the bots
disconnect after a run (31 after S5; 4, 44, 0 and 8 after four 60–90 s runs). That is after the report's last scrape, so no report counts them.
Drops while bots are connected were 0 in every run with the fix.

### Netcode at real-world RTT: adaptive input delay and window (2026-11-28)

Before: the client predicted at most 16 ticks (267 ms) and stalled from about 150 ms RTT. After: an adaptive input
delay (0–4 ticks) and prediction window (16–48 ticks), a median-based jitter and a lead controller that does not
snap on a TCP retransmit spike (docs/decisions.md). Same machine as above; server path unchanged.

**Latency matrix (in process).** `latency_matrix` in `crates/game/room/tests/client_e2e.rs`: 4 real
`ClientSession`s and the real room on a simulated TCP path (ordered; a "retransmitted" message arrives one RTT + 20 ms
late and holds the ones behind it), 4 s settle, then 120 s measured. Frozen = the predicted tick did not move for
more than 2 ticks (33 ms); a freeze is one stand-still of ≥ 100 ms. Late inputs = inputs the room had to replace.

| RTT / jitter / loss | frozen % before → after | freezes ≥ 100 ms per min | mean / max rollback depth | late inputs/s (4 players) | delay / window after |
|---|---|---|---|---|---|
| 4 ms / 1 / 0 % | 0 → 0 | 0 → 0 | 1.0 / 2 → 1.0 / 2 | 0 → 0 | 0 / 16 |
| 50 ms / 5 / 1 % | 0.54 → **0** | 0 → 0 | 6.4 / 13 → 4.8 / 12 | 1.34 → 2.35 | 0 / 16 |
| 150 ms / 15 / 1 % | 8.28 → **0.22** | 32.5 → **0.4** | 15.5 / 15 → 10.7 / 34 | 5.35 → 4.81 | 2 / 24 |
| 300 ms / 30 / 1 % | 16.74 → **1.67** | 33.5 → **5.5** | 14.4 / 15 → 23.7 / 47 | 58.5 → **8.19** | 4 / 44 |
| 300 ms / 30 / 0 % | 1.58 → **0** | 0 → 0 | 15.9 / 15 → 18.1 / 20 | 60.0 (all late) → **0** | 4 / 42 |

Before, every input of a 300 ms player reached the room late (the 16-tick window held the clock back), so the room
played repeat-last for them. After, with 1 % loss, 58–66 % of the frozen time is the window being full while a
retransmit holds the relay stream; the rest is lead snaps. Rollbacks are 60/s per client in every case (the busy
test input changes every few ticks).

**Real sockets (loadbot).** `--net-rtt/--net-jitter/--net-loss` put the same TCP-like delay line in front of the
verify bots (a real `ClientSession` each) on top of the real WebSocket to `bins/game`. 2 rooms × 8 bots, 16 of them
verify bots, 60 s, seed 52; before = the old node and client with the new loadbot's delay line.

| RTT / jitter / loss | RTT p50 / p99 measured | frozen % before → after | freezes ≥ 100 ms per min | stalls/s | mean rollback / max depth | lead snaps (16 bots) | delay / window after |
|---|---|---|---|---|---|---|---|
| 50 ms / 5 / 1 % | 58 / 128 ms | 0.50 → **0.06** | 0.1 → 0.1 | 0 → 0 | 6.4 / 15 → 4.9 / 12 | 186 → 13 | 1 / 16 |
| 150 ms / 15 / 1 % | 170 / 345 ms | 31.7 → **0.46** | 35.9 → **1.1** | 230 → 0.22 | 14.9 / 15 → 10.6 / 26 | 673 → 52 | 2 / 28 |
| 300 ms / 30 / 1 % | 344 / 745 ms | 53.0 → **2.16** | 35.7 → **5.3** | 240 → 2.9 | 13.8 / 15 → 22.2 / 47 | 734 → 106 | 4 / 48 |

0 disconnects, desyncs and resyncs in every run; server step / publish / lateness p99 at most 6 / 10 / 1 µs.

**Server hot path (L1, 40 rooms × 8 bots + 4 verify bots, 60 s, seed 52).** Already allocation-free per tick (D1,
`the_shard_loop_does_not_allocate_per_tick`), `TCP_NODELAY` on every socket, one frame per client per tick from the
room's frame arena, writers batching up to 9 frames per flush, no lock shared between rooms. The one per-message
allocation left on the io side, the 4 Hz `Pong`, now reuses a per-session buffer.

| L1 | RTT p50 / p99 | frame gap p50 / p99 | step / publish / lateness p99 | node CPU (avg) | tick gaps, drops, disconnects |
|---|---|---|---|---|---|
| before | 92 / 297 µs | 16.77 / 17.28 ms | 5 / 8 / 7 µs | 109 % | 0 |
| after | 105 / 313 µs | 16.77 / 16.90 ms | 5 / 7 / 1 µs | 109 % | 0 |

The node CPU is mostly the macOS spin (`GAME_SPIN_US` 6000 by default, about one core per shard), not the rooms.

**Rerun:**

```sh
cd apps/rust-api
cargo test --release -p rb_game_room --test client_e2e latency_matrix -- --ignored --nocapture
cargo bench -p rb_sim_netcode --features testkit --bench netcode -- predictor_reconcile
# a node as in "Bring up the online stack" (GAME_DIRECTORY=dev, GAME_DEV_MODE=1, loadbot kid), then:
target/release/rb_bin_loadbot --server ws://127.0.0.1:47000/play --admin http://127.0.0.1:47001/metrics \
  --server-id <id> --key <seed> --rooms 2 --verify-bots 16 --duration 60s --seed 52 \
  --net-rtt 150 --net-jitter 15 --net-loss 1      # the report's "client" block
target/release/rb_bin_loadbot ... --rooms 40 --duration 60s --verify-bots 4 --seed 52   # L1
```

## Join latency (Quick match to the first Running tick)

**Not measured yet**, before or after the fill wait, long poll and lobby preload (docs/decisions.md, "Join latency").
The target is under about 1.5 s for a solo `arena8` player. The default fill wait is 1 s of that, which leaves about
0.5 s for the round trips, the engine boot and the join; whether that is enough is not known.

`apps/web/e2e/latency.spec.ts` runs solo Quick matches in headless Chrome with a new browser context each run (cold
HTTP cache) and a random pause before each click, so a click does not lock to the phase of a server timer. Times are
from the click: `queued` (the POST answered), `ticket`, `socket` (first net report: the socket is open) and `running`
(first `Running` net state); `boot` is ticket → socket and `join` is socket → running. It reads only the page's fetches
and the net overlay, so the same file also measures an older web build.

Bring up the stack as in "Bring up the online stack and rerun", with these differences:

- `AUTH_EMAIL_BYPASS=true` on the API (the spec signs in by email).
- The production drivers, `CACHE_DRIVER=redis`, `PUBSUB_DRIVER=redis` and `QUEUE_DRIVER=redis`: the 1 s poll of the
  Redis job queue was part of the old delay, so a run on the memory queue understates "before".
- `LOG_LEVEL=info,rb_mod_matchmaking=debug` (API) and `LOG_LEVEL=info,rb_game_host=debug` (game node) for the
  server-side timings.

```sh
cd apps/web && pnpm build
E2E_ISOLATED_URL=http://localhost:4273 E2E_NOT_ISOLATED_URL=http://localhost:4274 \
  ONLINE_API=http://localhost:47101/v1 RUNS=10 LATENCY_REPORT=latency.json \
  pnpm exec playwright test --project=latency
```

For "before", run the same spec against the API, the game node and the web `dist` built from the old commit.
