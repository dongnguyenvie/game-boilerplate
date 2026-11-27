#!/usr/bin/env node
// Fails when a sim benchmark is slower than its committed limit (apps/rust-api/bench-gate.json),
// and reports each spec budget as met or missed. Runs the criterion benches (native), the wasm
// timings (scripts/bench-wasm.mjs) and sizes the built wasm, so run
// `pnpm --filter rust-api build:wasm` first (`pnpm gates:game` does).
//
//   node scripts/bench-gate.mjs [--limits <file>]
//
// The limits are medians of the reference machine named in the file. A measurement with no limit,
// or a limit with no measurement, also fails: the file and the benches cannot drift apart.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { cpus } from 'node:os';
import { join, resolve } from 'node:path';
import { brotliCompressSync, constants } from 'node:zlib';

import { root } from './lib/sim-wasm.mjs';

const rustDir = join(root, 'apps/rust-api');
// Emptied first, so a result of an earlier run can never pass the gate.
const work = join(rustDir, 'target/bench-gate');
const arg = process.argv.indexOf('--limits');
const limitsFile = arg > 0 ? resolve(process.argv[arg + 1]) : join(rustDir, 'bench-gate.json');
const limits = JSON.parse(readFileSync(limitsFile, 'utf8'));

function run(cmd, args, cwd, env = {}) {
  console.log(`> ${cmd} ${args.join(' ')}`);
  const r = spawnSync(cmd, args, { cwd, stdio: 'inherit', env: { ...process.env, ...env } });
  if (r.status !== 0) process.exit(r.status ?? 1);
}

rmSync(work, { recursive: true, force: true });
mkdirSync(work, { recursive: true });

// The game server's shipping profile. `--bench` keeps cargo off the libtest harnesses.
const criterion = join(work, 'criterion');
run(
  'cargo',
  [
    'bench',
    '--profile',
    'game-release',
    ...['rb_sim_rng', 'rb_sim_world', 'rb_bin_wasm', 'rb_sim_netcode', 'rb_game_room'].flatMap((p) => ['-p', p]),
    ...['rng', 'world', 'snapshot', 'netcode', 'room'].flatMap((b) => ['--bench', b]),
    // The B3 crowd (`rb_sim_netcode::testkit`).
    '--features',
    'rb_sim_netcode/testkit',
  ],
  rustDir,
  { CRITERION_HOME: criterion },
);

const native = {};
for (const name of readdirSync(criterion)) {
  const file = join(criterion, name, 'new/estimates.json');
  if (existsSync(file)) native[name] = JSON.parse(readFileSync(file, 'utf8')).median.point_estimate;
}

const wasmJson = join(work, 'wasm.json');
run(process.execPath, [join(root, 'scripts/bench-wasm.mjs'), '--json', wasmJson], root);
const wasm = Object.fromEntries(
  Object.entries(JSON.parse(readFileSync(wasmJson, 'utf8'))).map(([name, r]) => [name, r.median_ns]),
);

const bytes = readFileSync(join(root, 'packages/sim-wasm/pkg/sim_bg.wasm'));
const brotli = brotliCompressSync(bytes, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } });
const size = { wasm_brotli_bytes: brotli.length };

const time = (ns) =>
  ns >= 1e6 ? `${(ns / 1e6).toFixed(3)} ms` : ns >= 1e3 ? `${(ns / 1e3).toFixed(1)} us` : `${ns.toFixed(0)} ns`;
const kb = (n) => `${(n / 1024).toFixed(1)} KB`;

let failures = 0;
console.log(`\nbench-gate: ${cpus()[0].model}; limits recorded on ${limits.reference_machine}`);
for (const [group, measured, show] of [
  ['native', native, time],
  ['wasm', wasm, time],
  ['size', size, kb],
]) {
  const wanted = limits[group] ?? {};
  for (const name of new Set([...Object.keys(wanted), ...Object.keys(measured)])) {
    const limit = wanted[name];
    const got = measured[name];
    if (!limit || !Number.isFinite(limit.max) || !Number.isFinite(got)) {
      failures++;
      console.log(`FAIL ${name}: ${Number.isFinite(got) ? 'no limit in the file' : 'not measured'}`);
      continue;
    }
    const ok = got <= limit.max;
    if (!ok) failures++;
    const budget =
      limit.budget === undefined ? '' : `, budget ${show(limit.budget)} ${got <= limit.budget ? 'met' : 'MISSED'}`;
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}: ${show(got)} (max ${show(limit.max)}${budget})`);
  }
}

if (failures) {
  console.log(`\nbench-gate: ${failures} failure(s)`);
  process.exit(1);
}
console.log('\nbench-gate: ok');
