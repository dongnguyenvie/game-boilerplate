#!/usr/bin/env node
// `pnpm debug snapshot`: opens the web client in headless Chrome, lets it run, then writes what a coding agent
// needs to `.debug/<run>/` (docs/debug.md). The page must have the agent debug API: the dev server
// (`pnpm --filter web dev`), or a build made with VITE_AGENT_DEBUG=1. `pnpm debug game` runs a local game node
// built with the `agent-debug` feature, which `snapshot --game` joins and reads back.
import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

import { chromium } from '@playwright/test';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');

// Not 7000: macOS's AirPlay receiver listens there.
const GAME_WS = 'ws://localhost:7100/play';
const GAME_ADMIN = 'http://127.0.0.1:7102';

const USAGE = `usage: pnpm debug snapshot [options]
       pnpm debug game
       pnpm debug diff <a.bin> <b.bin>

snapshot:

  --url <url>       page to open (default http://localhost:5173/, the dev server)
  --query <q>       added to the URL, e.g. "renderer=2d&tier=D" or "online"
  --ms <n>          run this long after the first frame, in ms (default 2000)
  --input <json>    an __agent.input() request, run in order after the first frame; repeatable,
                    e.g. '{"move":[1,0],"fire":true,"ms":800}'
  --out <dir>       output folder (default .debug/<timestamp>)
  --headed          show the browser window
  --channel <name>  Playwright browser channel (default chrome; "chromium" for the bundled one)
  --game [ws url]   play online against a game node (default ${GAME_WS}, the one \`pnpm debug game\` runs):
                    the matchmaking API is mocked with a test ticket, Quick match is clicked, then the run
                    waits for the Running net state
  --slot <n>        the ticket's slot with --game (default 0)
  --game-admin <u>  the node's admin port, read after the run (default ${GAME_ADMIN} with --game):
                    server-rooms.json (/debug/rooms) and server-logs.jsonl (/debug/logs of this match)
  --desync          with --game: force a desync (__agent.desyncNow()) after the inputs and wait for it

With --game, a desync of this client (forced or not) is written as desync-client.bin, desync-server.bin
(the room's state at the same tick, /debug/desyncs), desync.json and desync-diff.txt (the fields that differ).

Writes state.json, logs.jsonl (page, worker and __agent logs), net.json (online), screenshot.png and
summary.json; prints the summary. Exit code 1 when the page logged an error or never drew a frame.

game:
  Runs \`cargo run -p rb_bin_game --features agent-debug\` with a dev setup: no Redis (any match id is a
  match), the e2e test ticket key, ws on :7100, admin on 127.0.0.1:7102, origin http://localhost:5173.
  Extra arguments go to cargo. The variables already in the environment win.

diff:
  Compares two World::save_into states field by field (the desync-*.bin files) with the built wasm sim
  (pnpm --filter rust-api build:wasm) and prints one line per word that differs.`;

/** The test ticket signer of the e2e specs (Node strips its types). */
const netStack = () => import('../e2e/net-stack.ts');

function fail(msg) {
  console.error(`agent-debug: ${msg}`);
  process.exit(2);
}

async function snapshot(argv) {
  const { values } = parseArgs({
    args: argv,
    options: {
      url: { type: 'string', default: 'http://localhost:5173/' },
      query: { type: 'string', default: '' },
      ms: { type: 'string', default: '2000' },
      input: { type: 'string', multiple: true, default: [] },
      out: { type: 'string' },
      headed: { type: 'boolean', default: false },
      channel: { type: 'string', default: 'chrome' },
      game: { type: 'string' },
      slot: { type: 'string', default: '0' },
      'game-admin': { type: 'string' },
      desync: { type: 'boolean', default: false },
      help: { type: 'boolean', short: 'h', default: false },
    },
  });
  if (values.help) {
    console.log(USAGE);
    return 0;
  }
  // `--game` alone: parseArgs needs a value, so the flag is passed as `--game=` or `--game <url>`.
  const gameUrl = values.game === undefined ? null : values.game || GAME_WS;
  const adminUrl = values['game-admin'] ?? (gameUrl ? GAME_ADMIN : null);
  const slot = Number(values.slot);
  const stack = gameUrl ? await netStack() : null;
  const url = new URL(values.url);
  if (stack) {
    url.searchParams.append('online', '');
    url.searchParams.append('api', stack.API_BASE);
    url.searchParams.append('token', 'agent-debug');
  }
  for (const [k, v] of new URLSearchParams(values.query)) url.searchParams.append(k, v);
  const ms = Number(values.ms);
  if (!Number.isFinite(ms) || ms < 0) fail(`--ms: not a number: ${values.ms}`);
  const inputs = values.input.map((s) => {
    try {
      return JSON.parse(s);
    } catch {
      return fail(`--input: not JSON: ${s}`);
    }
  });
  try {
    await fetch(url.origin, { signal: AbortSignal.timeout(3000) });
  } catch (e) {
    // Note: fetch and Chrome refuse some ports outright ("bad port", e.g. 4190).
    const why = e?.cause?.message ?? e?.message ?? e;
    fail(`nothing answers at ${url.origin} (${why}); start it with \`pnpm --filter web dev\``);
  }
  const run = new Date().toISOString().replace(/[:.]/g, '-');
  const out = resolve(values.out ?? join(ROOT, '.debug', run));
  await mkdir(out, { recursive: true });

  const t0 = Date.now();
  const lines = [];
  const log = (src, level, msg) => lines.push({ t: Date.now() - t0, src, level, msg });
  const browser = await chromium.launch({
    channel: values.channel === 'chromium' ? undefined : values.channel,
    headless: !values.headed,
    args: ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist'].filter(
      (a) => process.platform === 'darwin' || a !== '--use-angle=metal',
    ),
  });
  let summary;
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    const seen = new WeakSet();
    const onConsole = (src) => (m) =>
      log(src, m.type(), `${m.text()}${m.location().url ? ` (${m.location().url})` : ''}`);
    page.on('console', (m) => {
      seen.add(m);
      onConsole('page')(m);
    });
    page.on('worker', (w) => {
      log('page', 'info', `worker ${w.url()}`);
      // Newer Playwright reports worker console messages on the worker; older ones on the page.
      w.on?.('console', (m) => {
        if (!seen.has(m)) onConsole('worker')(m);
      });
    });
    page.on('pageerror', (e) => log('page', 'error', `pageerror: ${e.stack ?? e.message}`));
    page.on('requestfailed', (r) => log('page', 'error', `requestfailed: ${r.url()} ${r.failure()?.errorText ?? ''}`));
    page.on('response', (r) => {
      if (r.status() >= 400) log('page', 'error', `http ${r.status()}: ${r.url()}`);
    });

    if (stack) await stack.mockMatchApi(page, gameUrl, randomBytes(16), slot);
    await page.goto(url.href);
    if (stack) {
      await page
        .getByRole('button', { name: 'Quick match' })
        .click({ timeout: 15_000 })
        .catch((e) => log('page', 'error', `agent-debug: no Quick match button: ${e.message}`));
    }
    const hasApi = await page
      .waitForFunction(() => '__agent' in globalThis, null, { timeout: 15_000 })
      .then(() => true)
      .catch(() => false);
    let readyError = null;
    if (!hasApi) {
      readyError = 'no window.__agent: not a dev server or a VITE_AGENT_DEBUG=1 build';
    } else {
      readyError = await page.evaluate(() =>
        globalThis.__agent.ready(20_000).then(
          () => null,
          (e) => String(e?.message ?? e),
        ),
      );
    }
    if (!readyError && stack) {
      readyError = await page
        .waitForFunction(() => globalThis.__agent.state().net?.state === 'Running', null, { timeout: 15_000 })
        .then(
          () => null,
          () => 'the net state never reached Running (is the game node up? `pnpm debug game`)',
        );
    }
    if (!readyError) {
      for (const req of inputs) await page.evaluate((r) => globalThis.__agent.input(r), req);
      if (values.desync && stack) {
        const nudged = await page.evaluate(() => globalThis.__agent.desyncNow());
        if (!nudged) log('page', 'error', 'agent-debug: __agent.desyncNow() found no predicted world');
        else
          await page
            .waitForFunction(() => globalThis.__agent.desync().then((d) => d !== null), null, {
              timeout: 10_000,
              polling: 200,
            })
            .catch(() => log('page', 'error', 'agent-debug: forced a desync but the client saw none in 10 s'));
      }
      await page.waitForTimeout(ms);
    }
    const clientDesync = hasApi && stack ? await page.evaluate(() => globalThis.__agent.desync()) : null;
    const state = hasApi ? await page.evaluate(() => globalThis.__agent.state()) : null;
    const net = hasApi ? await page.evaluate(() => globalThis.__agent.net()) : null;
    const agentLogs = hasApi ? await page.evaluate(() => globalThis.__agent.logs(0)) : [];
    await page.screenshot({ path: join(out, 'screenshot.png') });

    // The page's console is already in `lines`; the API adds the engine fatals and net state changes.
    const extra = agentLogs.filter((l) => l.src !== 'console');
    const all = [
      ...lines,
      ...extra.map((l) => ({ t: null, pageT: l.t, src: `agent:${l.src}`, level: l.level, msg: l.msg })),
    ];
    await writeFile(join(out, 'logs.jsonl'), all.map((l) => JSON.stringify(l)).join('\n') + '\n');
    await writeFile(join(out, 'state.json'), JSON.stringify(state, null, 2) + '\n');
    if (net) await writeFile(join(out, 'net.json'), JSON.stringify(net, null, 2) + '\n');
    const server = adminUrl ? await serverSide(adminUrl, state?.matchId ?? null, out) : null;
    const desync = clientDesync ? await desyncSide(adminUrl, clientDesync, out) : null;
    const errors = lines.filter((l) => l.level === 'error').map((l) => l.msg);
    const agentErrors = extra.filter((l) => l.level === 'error').map((l) => l.msg);
    const me = state?.players?.[state.me];
    summary = {
      url: url.href,
      out: relative(process.cwd(), out) || '.',
      // A desync is a failure unless it was forced, and then the dump must have come back from both sides.
      ok:
        !readyError &&
        errors.length === 0 &&
        agentErrors.length === 0 &&
        !server?.error &&
        !server?.errors?.length &&
        (values.desync ? Boolean(desync && !desync.error) : !desync),
      readyError,
      tier: state?.tier ?? null,
      backend: state?.backend ?? null,
      tick: state?.tick ?? null,
      fatal: state?.fatal ?? null,
      net: state?.net ?? null,
      matchId: state?.matchId ?? null,
      server,
      desync,
      me: me ? { slot: me.slot, x: me.x, y: me.y, hp: me.hp, alive: me.alive } : null,
      fps: state?.perf?.fps ?? null,
      errors: [...errors, ...agentErrors].slice(0, 20),
    };
    await writeFile(join(out, 'summary.json'), JSON.stringify(summary, null, 2) + '\n');
  } finally {
    await browser.close();
  }
  console.log(JSON.stringify(summary, null, 2));
  return summary.ok ? 0 : 1;
}

/** Reads the node's `/debug/rooms` and this match's `/debug/logs` into `out`; a short summary back. */
async function serverSide(admin, matchId, out) {
  const get = async (path) => {
    const r = await fetch(new URL(path, admin), { signal: AbortSignal.timeout(3000) });
    if (r.status === 404) throw new Error(`${path}: 404 (a node built without --features agent-debug?)`);
    if (!r.ok) throw new Error(`${path}: http ${r.status}`);
    return r.json();
  };
  try {
    const rooms = await get('/debug/rooms');
    await writeFile(join(out, 'server-rooms.json'), JSON.stringify(rooms, null, 2) + '\n');
    // The server logs a match id as 32 hex digits; the API's uuid has dashes.
    const hex = matchId?.replaceAll('-', '').toLowerCase() ?? null;
    const q = hex ? `&q=${hex}` : '';
    const { logs } = await get(`/debug/logs?limit=1000${q}`);
    await writeFile(
      join(out, 'server-logs.jsonl'),
      logs.map((l) => JSON.stringify(l)).join('\n') + (logs.length ? '\n' : ''),
    );
    const warn = logs.filter((l) => l.level === 'WARN' || l.level === 'ERROR');
    return {
      admin,
      serverId: rooms.server_id,
      rooms: rooms.rooms,
      sessions: rooms.sessions,
      inRoom: hex ? rooms.matches.some((m) => m.match_id === hex) : null,
      logs: logs.length,
      errors: warn
        .filter((l) => l.level === 'ERROR')
        .map((l) => `${l.target}: ${l.message}`)
        .slice(0, 20),
      warnings: warn
        .filter((l) => l.level === 'WARN')
        .map((l) => `${l.target}: ${l.message}`)
        .slice(0, 20),
    };
  } catch (e) {
    return { admin, error: String(e?.cause?.message ?? e?.message ?? e) };
  }
}

/** The built wasm sim's `state_diff` (scripts/lib/sim-wasm.mjs). */
async function stateDiff(a, b) {
  const { loadSim } = await import('../../../scripts/lib/sim-wasm.mjs');
  const sim = await loadSim();
  if (typeof sim.state_diff !== 'function') throw new Error('the wasm build has no state_diff: run build:wasm');
  return sim.state_diff(a, b);
}

/**
 * The client's desync dump against the room's state at the same tick (`/debug/desyncs`): both states, their
 * meta and the field diff go to `out`.
 */
async function desyncSide(admin, client, out) {
  const clientState = Buffer.from(client.state, 'base64');
  await writeFile(join(out, 'desync-client.bin'), clientState);
  const meta = { client: { ...client, state: undefined, bytes: clientState.length }, server: null };
  const res = {
    tick: client.tick,
    count: client.count,
    clientHash: client.clientHash,
    serverHash: client.serverHash,
    fields: null,
    error: null,
  };
  try {
    if (!admin) throw new Error('no --game-admin: the room side is unknown');
    const hex = client.matchId?.replaceAll('-', '').toLowerCase() ?? '';
    const r = await fetch(new URL(`/debug/desyncs?match_id=${hex}`, admin), { signal: AbortSignal.timeout(3000) });
    if (!r.ok) throw new Error(`/debug/desyncs: http ${r.status}`);
    const { desyncs } = await r.json();
    const d = desyncs.findLast((x) => x.tick === client.tick && x.slot === client.me) ?? desyncs.at(-1);
    if (!d) throw new Error('the room kept no state for this desync (an older tick than its 8 kept states?)');
    const serverState = Buffer.from(d.state_hex, 'hex');
    await writeFile(join(out, 'desync-server.bin'), serverState);
    meta.server = { ...d, state_hex: undefined, bytes: serverState.length };
    if (d.tick !== client.tick) throw new Error(`the room's dump is of tick ${d.tick}, the client's of ${client.tick}`);
    const text = await stateDiff(clientState, serverState);
    await writeFile(join(out, 'desync-diff.txt'), `# a = client (slot ${client.me}), b = server\n${text}`);
    res.fields = [
      ...new Set(
        text
          .split('\n')
          .slice(1)
          .filter(Boolean)
          .map((l) => l.split(/[[:]/)[0]),
      ),
    ];
  } catch (e) {
    res.error = String(e?.message ?? e);
  }
  await writeFile(join(out, 'desync.json'), JSON.stringify(meta, null, 2) + '\n');
  return res;
}

/** `pnpm debug diff a.bin b.bin`. */
async function diff(argv) {
  if (argv.length !== 2) fail('diff: two state files, e.g. .debug/<run>/desync-client.bin desync-server.bin');
  const [a, b] = await Promise.all(argv.map((f) => readFile(f)));
  const text = await stateDiff(a, b);
  process.stdout.write(text);
  return text.startsWith('error') ? 2 : 0;
}

/** `pnpm debug game`: a local game node with the agent debug routes (no Docker, Redis or API). */
async function game(argv) {
  const { publicKeyEntry, SERVER_ID } = await netStack();
  const env = {
    GAME_ENV: 'development',
    GAME_SERVER_ID: SERVER_ID,
    GAME_TICKET_KEYS: publicKeyEntry(),
    GAME_DIRECTORY: 'dev',
    GAME_BIND: '127.0.0.1:7100',
    GAME_PUBLIC_URL: GAME_WS,
    GAME_ADMIN_BIND: GAME_ADMIN.replace('http://', ''),
    GAME_ALLOWED_ORIGINS: 'http://localhost:5173',
    LOG_LEVEL: 'info',
    ...process.env,
  };
  const args = ['run', '-p', 'rb_bin_game', '--features', 'agent-debug', ...argv];
  console.error(`agent-debug: cargo ${args.join(' ')} (ws ${env.GAME_PUBLIC_URL}, admin ${env.GAME_ADMIN_BIND})`);
  const child = spawn('cargo', args, { cwd: join(ROOT, 'apps/rust-api'), env, stdio: 'inherit' });
  for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => child.kill(sig));
  return new Promise((done) => child.on('exit', (code) => done(code ?? 1)));
}

const [cmd, ...rest] = process.argv.slice(2);
if (cmd === 'snapshot') process.exit(await snapshot(rest));
if (cmd === 'game') process.exit(await game(rest));
if (cmd === 'diff') process.exit(await diff(rest));
console.log(USAGE);
process.exit(cmd === undefined || cmd === '--help' || cmd === '-h' ? 0 : 2);
