#!/usr/bin/env node
// Native ↔ wasm determinism (v4 §8): replays the committed golden files through the built wasm
// `Sim` (JS writes the command words, as the worker does) and compares `state_hash` with the
// committed values, which `cargo test -p rb_sim_world --test replay` holds the native build to.
// Run `pnpm --filter rust-api build:wasm` first. Format: crates/sim/world/tests/common/mod.rs.
// T9 (server spec §10): then replays one native client of a room run (lag, jitter, loss, a late
// join) through the wasm `NetSim`: same messages, inputs and times must step the same ticks to the
// same world hashes, and the server's hash checks must pass (no resync). The native side writes
// and holds the fixture: crates/game/room/tests/client_e2e.rs `net_replay_fixture_for_the_wasm_client`.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { loadSim, root } from './lib/sim-wasm.mjs';

const FIXTURES = join(root, 'apps/rust-api/crates/sim/world/tests/fixtures');
// `(file, ticks, hashes)`: a truncated fixture must not pass by checking nothing.
const NET_REPLAY = join(root, 'apps/rust-api/crates/game/room/tests/fixtures/net-replay.txt');
/** `NetStats` word indices (field order: packages/engine/src/net/net-types.ts). */
const STAT = { confirmedTick: 9, rollbacks: 11, resyncs: 15 };

const GOLDEN = [
  ['replay-small.txt', 600, 600],
  ['replay-50k.txt', 600, 10],
];

function parse(text) {
  const replay = { config: null, cmds: new Map(), hashes: new Map() };
  for (const line of text.split('\n')) {
    if (!line || line.startsWith('#')) continue;
    const [tag, ...w] = line.split(' ');
    if (tag === 'config') {
      const [seed, tickHz, decos, botMask, ticks] = w;
      replay.config = {
        seed: BigInt(seed),
        tickHz: Number(tickHz),
        decos: Number(decos),
        botMask: Number(botMask),
        ticks: Number(ticks),
      };
    } else if (tag === 'cmd') {
      const [tick, ...words] = w.map(Number);
      if (!replay.cmds.has(tick)) replay.cmds.set(tick, []);
      replay.cmds.get(tick).push(words);
    } else if (tag === 'hash') {
      replay.hashes.set(Number(w[0]), w[1]);
    } else {
      throw new Error(`unknown line: ${line}`);
    }
  }
  return replay;
}

const hex = (v) => (v >>> 0).toString(16).padStart(8, '0');

const raw = await loadSim();
let failed = false;
for (const [file, ticks, count] of GOLDEN) {
  const { config, cmds, hashes } = parse(readFileSync(join(FIXTURES, file), 'utf8'));
  if (config.ticks !== ticks || hashes.size !== count) {
    console.error(`check-wasm-hash: ${file}: expected ${ticks} ticks and ${count} hashes`);
    process.exit(1);
  }
  const { seed, tickHz, decos, botMask } = config;
  const sim = new raw.Sim(Number(seed & 0xffffffffn), Number(seed >> 32n), tickHz, decos, botMask);
  let checked = 0;
  for (let tick = 1; tick <= ticks; tick++) {
    const batch = cmds.get(tick) ?? [];
    if (batch.length > sim.input_cap()) throw new Error(`${file}: tick ${tick} has too many commands`);
    // A fresh view every tick: growing wasm memory detaches the old buffer.
    const words = new Uint32Array(raw.wasm_memory().buffer, sim.input_ptr(), batch.length * 4);
    batch.forEach((cmd, i) => words.set(cmd, i * 4));
    sim.push_inputs(batch.length);
    sim.step();
    const want = hashes.get(tick);
    if (want === undefined) continue;
    const got = hex(sim.state_hash_hi()) + hex(sim.state_hash_lo());
    if (got !== want) {
      console.error(`check-wasm-hash: ${file}: first mismatch at tick ${tick}: wasm ${got}, native ${want}`);
      failed = true;
      break;
    }
    checked++;
  }
  sim.free();
  if (checked === count) console.log(`check-wasm-hash: ${file}: ${checked} hashes equal native`);
}
if (!failed) failed = !netReplay(raw);
process.exit(failed ? 1 : 0);

function netReplay(raw) {
  const fail = (msg) => {
    console.error(`check-wasm-hash: net-replay.txt: ${msg}`);
    return false;
  };
  const bytes = (h) => Uint8Array.from(h.match(/../g) ?? [], (b) => parseInt(b, 16));
  const msgs = new Map();
  const inputs = new Map();
  const advs = new Map();
  let hello = null;
  let end = null;
  for (const line of readFileSync(NET_REPLAY, 'utf8').split('\n')) {
    if (!line || line.startsWith('#')) continue;
    const [tag, ms, ...w] = line.split(' ');
    const t = Number(ms);
    if (tag === 'hello') hello = { ms: t, ticket: bytes(w[0]), fp: BigInt(`0x${w[1]}`) };
    else if (tag === 'msg') msgs.set(t, [...(msgs.get(t) ?? []), bytes(w[0])]);
    else if (tag === 'in') inputs.set(t, w.map(Number));
    else if (tag === 'adv') advs.set(t, { stepped: Number(w[0]), tick: Number(w[1]), hash: w[2] });
    else if (tag === 'end') end = { ms: t, confirmed: Number(w[0]), rollbacks: Number(w[1]), resyncs: Number(w[2]) };
    else return fail(`unknown line: ${line}`);
  }
  if (!hello || !end || advs.size < 300) return fail(`truncated (${advs.size} stepping advances)`);

  const sim = new raw.NetSim(0);
  const mem = () => raw.wasm_memory().buffer;
  const inbox = (b) => {
    if (b.length > sim.net_inbox_cap()) throw new Error('message over the inbox');
    new Uint8Array(mem(), sim.net_inbox_ptr(), b.length).set(b);
  };
  inbox(hello.ticket);
  sim.net_hello(hello.ticket.length, Number(hello.fp & 0xffffffffn), Number(hello.fp >> 32n), hello.ms);
  sim.net_outbox_clear();
  let input = null;
  let checked = 0;
  try {
    for (let t = hello.ms + 1; t <= end.ms; t++) {
      for (const m of msgs.get(t) ?? []) {
        inbox(m);
        sim.net_on_message(m.length, t);
      }
      input = inputs.get(t) ?? input;
      if (input) {
        new Uint32Array(mem(), sim.input_ptr(), 4).set(input);
        sim.push_inputs(1);
      }
      const stepped = sim.net_advance(t);
      sim.net_outbox_clear();
      const want = advs.get(t);
      if (stepped === 0 && !want) continue;
      const got = { stepped, tick: sim.tick(), hash: hex(sim.state_hash_hi()) + hex(sim.state_hash_lo()) };
      if (!want || got.stepped !== want.stepped || got.tick !== want.tick || got.hash !== want.hash) {
        return fail(
          `first mismatch at ${t} ms: wasm ${JSON.stringify(got)}, native ${JSON.stringify(want ?? 'no step')}`,
        );
      }
      checked++;
    }
    const st = new Uint32Array(mem(), sim.net_stats_ptr(), 16);
    const s = { confirmed: st[STAT.confirmedTick], rollbacks: st[STAT.rollbacks], resyncs: st[STAT.resyncs] };
    if (s.confirmed !== end.confirmed || s.rollbacks !== end.rollbacks || s.resyncs !== 0) {
      return fail(`end stats: wasm ${JSON.stringify(s)}, native ${JSON.stringify(end)}`);
    }
    console.log(
      `check-wasm-hash: net-replay.txt: ${checked} stepping advances and hashes equal native ` +
        `(${s.rollbacks} rollbacks, confirmed tick ${s.confirmed}, 0 resyncs)`,
    );
    return true;
  } finally {
    sim.free();
  }
}
