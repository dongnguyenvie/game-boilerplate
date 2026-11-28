#!/usr/bin/env node
// `pnpm debug snapshot`: opens the web client in headless Chrome, lets it run, then writes what a coding agent
// needs to `.debug/<run>/` (docs/debug.md). The page must have the agent debug API: the dev server
// (`pnpm --filter web dev`), or a build made with VITE_AGENT_DEBUG=1.
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

import { chromium } from '@playwright/test';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');

const USAGE = `usage: pnpm debug snapshot [options]

  --url <url>       page to open (default http://localhost:5173/, the dev server)
  --query <q>       added to the URL, e.g. "renderer=2d&tier=D" or "online"
  --ms <n>          run this long after the first frame, in ms (default 2000)
  --input <json>    an __agent.input() request, run in order after the first frame; repeatable,
                    e.g. '{"move":[1,0],"fire":true,"ms":800}'
  --out <dir>       output folder (default .debug/<timestamp>)
  --headed          show the browser window
  --channel <name>  Playwright browser channel (default chrome; "chromium" for the bundled one)

Writes state.json, logs.jsonl (page, worker and __agent logs), net.json (online), screenshot.png and
summary.json; prints the summary. Exit code 1 when the page logged an error or never drew a frame.`;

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
      help: { type: 'boolean', short: 'h', default: false },
    },
  });
  if (values.help) {
    console.log(USAGE);
    return 0;
  }
  const url = new URL(values.url);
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

    await page.goto(url.href);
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
    if (!readyError) {
      for (const req of inputs) await page.evaluate((r) => globalThis.__agent.input(r), req);
      await page.waitForTimeout(ms);
    }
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
    const errors = lines.filter((l) => l.level === 'error').map((l) => l.msg);
    const agentErrors = extra.filter((l) => l.level === 'error').map((l) => l.msg);
    const me = state?.players?.[state.me];
    summary = {
      url: url.href,
      out: relative(process.cwd(), out) || '.',
      ok: !readyError && errors.length === 0 && agentErrors.length === 0,
      readyError,
      tier: state?.tier ?? null,
      backend: state?.backend ?? null,
      tick: state?.tick ?? null,
      fatal: state?.fatal ?? null,
      net: state?.net ?? null,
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

const [cmd, ...rest] = process.argv.slice(2);
if (cmd === 'snapshot') process.exit(await snapshot(rest));
console.log(USAGE);
process.exit(cmd === undefined || cmd === '--help' || cmd === '-h' ? 0 : 2);
