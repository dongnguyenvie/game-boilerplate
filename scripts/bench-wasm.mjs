#!/usr/bin/env node
// Times `Sim::step` and `Sim::write_snapshot` in the release wasm under Node (V8), for the wasm
// budgets of docs/specs/client.md §0.2 and §7.4: 8 bot players + 50k decos. Not a browser worker.
//
//   node scripts/bench-wasm.mjs [--json <file>]
import { writeFileSync } from 'node:fs';

import { loadSim } from './lib/sim-wasm.mjs';

const WARMUP = 600;
const SAMPLES = 3000;
const raw = await loadSim();

function measure(halfW, halfH) {
  const sim = new raw.Sim(1, 0, 60, 50_000, 0xff);
  const step = new Float64Array(SAMPLES);
  const write = new Float64Array(SAMPLES);
  for (let i = -WARMUP; i < SAMPLES; i++) {
    const a = performance.now();
    sim.step();
    const b = performance.now();
    sim.write_snapshot(0, 0, halfW, halfH, 0);
    const c = performance.now();
    if (i >= 0) {
      step[i] = b - a;
      write[i] = c - b;
    }
  }
  // The timed loop did the work: every tick ran and the last snapshot holds the whole world.
  const header = new Uint32Array(raw.wasm_memory().buffer, sim.snapshot_ptr(), 16);
  const [tick, instances, visible] = [header[4], header[7], header[8]];
  if (tick !== WARMUP + SAMPLES || instances !== 8 + 256 + 50_000 || visible === 0) {
    throw new Error(`bench-wasm: unexpected snapshot: tick ${tick}, ${instances} slots, ${visible} visible`);
  }
  console.log(`bench-wasm: ${tick} ticks, ${instances} slots, ${visible} visible in the last snapshot`);
  sim.free();
  return { step: stats(step), write: stats(write) };
}

function stats(ms) {
  ms.sort();
  const at = (q) => ms[Math.min(ms.length - 1, Math.floor(ms.length * q))] * 1e6;
  return { median_ns: at(0.5), p99_ns: at(0.99) };
}

// The whole arena in view (the worst case), and a 48 x 28 u camera.
const all = measure(100, 100);
const culled = measure(24, 14);
const results = {
  wasm_step_50k: all.step,
  wasm_snapshot_write_50k_all_visible: all.write,
  wasm_snapshot_write_50k_culled: culled.write,
};
for (const [name, r] of Object.entries(results)) {
  console.log(`${name}  median ${(r.median_ns / 1e6).toFixed(3)} ms  p99 ${(r.p99_ns / 1e6).toFixed(3)} ms`);
}
const out = process.argv.indexOf('--json');
if (out > 0) writeFileSync(process.argv[out + 1], JSON.stringify(results, null, 2));
