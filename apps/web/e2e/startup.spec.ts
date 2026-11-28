// Startup cost: the bytes a first visit downloads and the time from navigation to the first frame,
// on a cold cache. The build is served by a small server here that adds latency and a shared
// bandwidth limit to every response (the sim worker's fetches too, which CDP page throttling does
// not reach) and compresses with brotli like a CDN. `DIST=<dir>` measures another build.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join, normalize, resolve } from 'node:path';
import { brotliCompressSync, constants } from 'node:zlib';

import { expect, test } from '@playwright/test';

import { collectErrors, readProbe } from './game';

const DIST = resolve(process.env.DIST ?? 'dist');
const RUNS = Number(process.env.RUNS ?? 5);

/** `local` shows the CPU cost alone; `mobile` is a mid-range mobile link. */
const NETWORKS = {
  local: { latencyMs: 0, bytesPerMs: Infinity },
  mobile: { latencyMs: 80, bytesPerMs: 10_000_000 / 8 / 1000 },
} as const;

const TYPES: Record<string, string> = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.wasm': 'application/wasm',
};

interface Fetched {
  path: string;
  raw: number;
  sent: number;
}

const cache = new Map<string, { raw: number; body: Buffer }>();

function load(path: string): { raw: number; body: Buffer } {
  let hit = cache.get(path);
  if (!hit) {
    const raw = readFileSync(join(DIST, path));
    const body = brotliCompressSync(raw, { params: { [constants.BROTLI_PARAM_QUALITY]: 9 } });
    cache.set(path, (hit = { raw: raw.length, body }));
  }
  return hit;
}

/** One link shared by all responses: chunks leave in order, each when the link is free again. */
function throttledServer(latencyMs: number, bytesPerMs: number, log: Fetched[]): Server {
  let linkFree = 0;
  const send = (res: ServerResponse, body: Buffer, at: number): void => {
    if (at >= body.length) return void res.end();
    const chunk = body.subarray(at, at + 16 * 1024);
    const now = performance.now();
    linkFree = Math.max(linkFree, now) + chunk.length / bytesPerMs;
    setTimeout(() => {
      res.write(chunk);
      send(res, body, at + chunk.length);
    }, linkFree - now);
  };
  return createServer((req, res) => {
    const url = new URL(req.url ?? '/', 'http://localhost');
    const path = url.pathname === '/' ? 'index.html' : normalize(url.pathname).replace(/^[/\\]+/, '');
    let file;
    try {
      file = load(path);
    } catch {
      res.writeHead(404).end();
      return;
    }
    log.push({ path, raw: file.raw, sent: file.body.length });
    setTimeout(() => {
      res.writeHead(200, {
        'Content-Type': TYPES[extname(path)] ?? 'application/octet-stream',
        'Content-Encoding': 'br',
        'Content-Length': file.body.length,
        'Cache-Control': 'no-store',
        'Cross-Origin-Opener-Policy': 'same-origin',
        'Cross-Origin-Embedder-Policy': 'require-corp',
      });
      send(res, file.body, 0);
    }, latencyMs);
  });
}

const median = (v: number[]): number => [...v].sort((a, b) => a - b)[Math.floor(v.length / 2)] ?? NaN;

for (const [network, link] of Object.entries(NETWORKS)) {
  for (const view of ['renderer=2d', 'backend=webgl2', 'backend=webgpu'] as const) {
    const name = `startup-${network}-${view === 'renderer=2d' ? '2d' : view.slice('backend='.length)}`;
    test(name, async ({ browser }) => {
      test.setTimeout(300_000);
      // Compressed before the first request, so the server's own work is not timed.
      const log: Fetched[] = [];
      const server = throttledServer(link.latencyMs, link.bytesPerMs, log);
      await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
      const url = `http://localhost:${(server.address() as AddressInfo).port}/?${view}&debug`;
      const times: number[] = [];
      let files: Fetched[] = [];
      for (let run = -1; run < RUNS; run++) {
        // A fresh context has an empty cache. Run -1 warms the server and the GPU process.
        const context = await browser.newContext({ viewport: { width: 1280, height: 720 } });
        const page = await context.newPage();
        const errors = collectErrors(page);
        await page.addInitScript(() => {
          const w = window as unknown as { __firstFrameMs?: number; __game?: { read(): unknown } };
          const step = (): void => {
            // The probe answers from the first frame on; one rAF later that frame has been drawn.
            if (w.__game?.read()) requestAnimationFrame(() => (w.__firstFrameMs = performance.now()));
            else requestAnimationFrame(step);
          };
          requestAnimationFrame(step);
        });
        log.length = 0;
        await page.goto(url, { waitUntil: 'commit' });
        await expect.poll(() => readProbe(page).catch(() => null), { timeout: 30_000 }).not.toBeNull();
        const handle = await page.waitForFunction(
          () => (window as unknown as { __firstFrameMs?: number }).__firstFrameMs,
        );
        if (run >= 0) times.push((await handle.jsonValue()) as number);
        files = [...log];
        expect(errors).toEqual([]);
        await context.close();
      }
      server.close();
      const sum = (pick: (f: Fetched) => number, ext: string): number =>
        files.filter((f) => f.path.endsWith(ext)).reduce((a, f) => a + pick(f), 0);
      const kb = (n: number): number => Math.round(n / 102.4) / 10;
      const result = {
        name,
        firstFrameMs: { median: Math.round(median(times)), runs: times.map(Math.round) },
        jsKb: { raw: kb(sum((f) => f.raw, '.js')), brotli: kb(sum((f) => f.sent, '.js')) },
        wasmKb: { raw: kb(sum((f) => f.raw, '.wasm')), brotli: kb(sum((f) => f.sent, '.wasm')) },
        files: files.map((f) => `${f.path} ${kb(f.raw)} / ${kb(f.sent)}`),
      };
      mkdirSync('test-results-perf', { recursive: true });
      writeFileSync(`test-results-perf/${name}.json`, `${JSON.stringify(result, null, 2)}\n`);
      console.log(
        `${name}: first frame ${result.firstFrameMs.median} ms (${result.firstFrameMs.runs.join(', ')}), ` +
          `js ${result.jsKb.raw} KB (${result.jsKb.brotli} br), wasm ${result.wasmKb.raw} KB (${result.wasmKb.brotli} br), ` +
          `${files.length} requests`,
      );
    });
  }
}
