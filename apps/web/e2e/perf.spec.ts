// T8 (docs/specs/client.md §14, budgets of §0.2): 50k decorative entities, 20 s per run. Prints one
// line per run and writes every number to test-results/perf/<name>.json; docs/performance.md holds
// the last results. Env: HEADED=1, UNCAPPED=1 (no vsync: FPS shows the headroom), DPR=2.
import { mkdirSync, writeFileSync } from 'node:fs';

import { expect, test, type CDPSession, type Page } from '@playwright/test';

import { VIEWS, collectErrors, gameUrl, probe, readProbe, type Tier, type View } from './game';

const DECO = 50_000;
const WARMUP_MS = 5_000;
const RUN_MS = 20_000;
const UNCAPPED = process.env.UNCAPPED === '1';
const DPR = Number(process.env.DPR ?? 1);
/** `play`: the follow camera. `arena`: the whole arena on screen, every entity visible. */
const ZOOMS = { play: 28, arena: 220 } as const;
type Zoom = keyof typeof ZOOMS;

test.use({
  viewport: { width: 1920, height: 1080 },
  deviceScaleFactor: DPR,
  launchOptions: {
    args: [
      '--enable-gpu',
      '--ignore-gpu-blocklist',
      ...(process.platform === 'darwin' ? ['--use-angle=metal'] : []),
      ...(UNCAPPED ? ['--disable-frame-rate-limit', '--disable-gpu-vsync'] : []),
    ],
  },
});

interface Dist {
  p50: number;
  p95: number;
  p99: number;
  max: number;
  mean: number;
}

interface Samples {
  [name: string]: number[];
}

/** Collects the engine's `frame:*` measures, the rAF intervals and `uploadMs`, once per frame. */
async function startSampling(page: Page): Promise<void> {
  await page.evaluate(() => {
    const w = window as unknown as {
      __samples: Samples;
      __stop: boolean;
      __game: { read(): { render: { uploadMs: number } } };
    };
    const samples: Samples = {
      interval: [],
      upload: [],
      'frame:acquire': [],
      'frame:app': [],
      'frame:draw': [],
      'frame:total': [],
    };
    w.__samples = samples;
    w.__stop = false;
    performance.clearMeasures();
    const observer = new PerformanceObserver((list) => {
      for (const e of list.getEntries()) samples[e.name]?.push(e.duration);
      performance.clearMeasures();
    });
    observer.observe({ entryTypes: ['measure'] });
    let last = 0;
    const step = (now: number): void => {
      if (w.__stop) {
        observer.disconnect();
        return;
      }
      if (last > 0) samples.interval!.push(now - last);
      last = now;
      samples.upload!.push(w.__game.read().render.uploadMs);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
}

const stopSampling = (page: Page): Promise<Samples> =>
  page.evaluate(() => {
    const w = window as unknown as { __samples: Samples; __stop: boolean };
    w.__stop = true;
    return w.__samples;
  });

function dist(values: number[]): Dist {
  const s = [...values].sort((a, b) => a - b);
  const at = (q: number): number => s[Math.min(s.length - 1, Math.floor(s.length * q))] ?? NaN;
  const r = (n: number): number => Math.round(n * 1000) / 1000;
  return {
    p50: r(at(0.5)),
    p95: r(at(0.95)),
    p99: r(at(0.99)),
    max: r(at(1)),
    mean: r(s.reduce((a, b) => a + b, 0) / s.length),
  };
}

/** Seconds the renderer's main thread spent in tasks: our frame plus GC, compositing and messages. */
async function taskSeconds(cdp: CDPSession): Promise<number> {
  const { metrics } = await cdp.send('Performance.getMetrics');
  return metrics.find((m) => m.name === 'TaskDuration')?.value ?? NaN;
}

/** Walks the player back and forth while firing, so the camera, cull set and input ring all move. */
async function play(page: Page, ms: number): Promise<void> {
  const end = Date.now() + ms;
  await page.mouse.move(1400, 400);
  await page.keyboard.down('Space');
  for (let leg = 0; Date.now() < end; leg++) {
    const key = ['KeyA', 'KeyW', 'KeyD', 'KeyS'][leg % 4]!;
    await page.keyboard.down(key);
    await page.waitForTimeout(Math.max(0, Math.min(1500, end - Date.now())));
    await page.keyboard.up(key);
    await page.mouse.move(600 + (leg % 5) * 180, 300 + (leg % 3) * 200);
  }
  await page.keyboard.up('Space');
}

const runs: [Tier, View, Zoom][] = [];
for (const tier of ['A', 'B', 'D'] as const) {
  for (const view of VIEWS) {
    runs.push([tier, view, 'play']);
    if (tier === 'A') runs.push([tier, view, 'arena']);
  }
}

for (const [tier, view, zoom] of runs) {
  const name = `${tier}-${view}-${zoom}${DPR === 1 ? '' : `-dpr${DPR}`}${UNCAPPED ? '-uncapped' : ''}${process.env.HEADED === '1' ? '-headed' : ''}`;
  test(`perf ${name}`, async ({ page, browser }, info) => {
    const errors = collectErrors(page);
    await page.goto(gameUrl(tier, view, `deco=${DECO}&zoom=${ZOOMS[zoom]}`));
    await expect.poll(() => readProbe(page)).not.toBeNull();
    await page.waitForTimeout(WARMUP_MS);

    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Performance.enable');
    const start = await probe(page);
    await startSampling(page);
    const task0 = await taskSeconds(cdp);
    const t0 = Date.now();
    await play(page, RUN_MS);
    const task1 = await taskSeconds(cdp);
    const seconds = (Date.now() - t0) / 1000;
    const samples = await stopSampling(page);
    const end = await probe(page);

    const frames = samples.interval!.length;
    const app = dist(samples['frame:app']!);
    const draw = dist(samples['frame:draw']!);
    const upload = dist(samples.upload!);
    const result = {
      name,
      tier,
      view,
      zoom,
      dpr: DPR,
      uncapped: UNCAPPED,
      headed: process.env.HEADED === '1',
      chrome: browser.version(),
      backend: end.render.backend,
      seconds,
      frames,
      fps: Math.round((frames / seconds) * 10) / 10,
      intervalMs: dist(samples.interval!),
      totalMs: dist(samples['frame:total']!),
      acquireMs: dist(samples['frame:acquire']!),
      appMs: app,
      drawMs: draw,
      uploadMs: upload,
      /** All main-thread task time over the run divided by the frames drawn. */
      busyMsPerFrame: Math.round(((task1 - task0) / frames) * 1e6) / 1000,
      drawCalls: end.render.drawCalls,
      triangles: end.render.triangles,
      visible: end.visible,
      total: end.total,
      tickUsAvg: end.perf.tickUsAvg,
      tickUsMax: end.perf.tickUsMax,
      ticks: end.tick - start.tick,
      ticksDropped: end.perf.ticksDropped - start.perf.ticksDropped,
      snapsSkipped: end.perf.snapsSkipped - start.perf.snapsSkipped,
      torn: end.perf.torn,
      tornDraws: end.perf.tornDraws,
      stale: end.perf.stale,
      eventsLost: end.perf.eventsLost,
      inputDropped: end.perf.inputDropped,
    };
    mkdirSync('test-results-perf', { recursive: true });
    writeFileSync(`test-results-perf/${name}.json`, `${JSON.stringify(result, null, 2)}\n`);
    await page.screenshot({ path: info.outputPath(`${name}.png`) });
    console.log(
      `${name}: fps ${result.fps}, main total p50/p95 ${result.totalMs.p50}/${result.totalMs.p95} ms, ` +
        `busy ${result.busyMsPerFrame} ms/frame, acquire p95 ${result.acquireMs.p95}, upload p95 ${upload.p95}, ` +
        `draw p95 ${draw.p95}, app p95 ${app.p95}, tick avg/max ${result.tickUsAvg}/${result.tickUsMax} µs, ` +
        `calls ${result.drawCalls}, visible ${result.visible}, torn ${result.torn}/${result.tornDraws}, ` +
        `stale ${result.stale}, dropped ${result.ticksDropped}, skipped ${result.snapsSkipped}`,
    );

    // Soft: a missed budget fails the run but still reports the others.
    expect(result.total).toBeGreaterThan(DECO);
    expect.soft(result.fps, 'FPS (desktop budget 60)').toBeGreaterThanOrEqual(59);
    expect.soft(result.totalMs.p95, 'main thread per frame, p95 ms').toBeLessThanOrEqual(6);
    expect.soft(result.drawCalls, 'draw calls').toBeLessThanOrEqual(view === '2d' ? 8 : 12);
    expect.soft(result.torn, 'torn acquires').toBe(0);
    expect.soft(result.tornDraws, 'slots changed during a draw').toBe(0);
    expect(errors).toEqual([]);
  });
}
