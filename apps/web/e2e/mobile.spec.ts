// Mobile viewport check: phone and tablet sizes with their device pixel ratio and touch, so the
// page starts in touch mode. Reports the canvas's backing size (what the DPR cap decides), frame
// times and main-thread time per frame. This is desktop Chrome with an emulated viewport: it does
// not measure a phone's CPU or GPU. (Chrome's CPU throttle is not used: it pauses the thread in
// slices, so most sub-millisecond measures miss it and their percentiles mean nothing.)
import { mkdirSync, writeFileSync } from 'node:fs';

import { expect, test } from '@playwright/test';

import { collectErrors, probe, readProbe } from './game';
import { ISOLATED } from '../playwright.config';

const RUN_MS = 15_000;

/** CSS size and devicePixelRatio, landscape. */
const DEVICES = {
  phone: { width: 844, height: 390, dpr: 3 },
  'phone-large': { width: 932, height: 430, dpr: 3 },
  tablet: { width: 1366, height: 1024, dpr: 2 },
} as const;

for (const [device, d] of Object.entries(DEVICES)) {
  for (const view of ['renderer=2d', 'renderer=3d&backend=webgl2'] as const) {
    const name = `mobile-${device}-${view === 'renderer=2d' ? '2d' : '3d-webgl2'}`;
    test(name, async ({ browser }) => {
      test.setTimeout(120_000);
      const context = await browser.newContext({
        viewport: { width: d.width, height: d.height },
        deviceScaleFactor: d.dpr,
        hasTouch: true,
        isMobile: true,
      });
      const page = await context.newPage();
      const errors = collectErrors(page);
      await page.goto(`${ISOLATED}/?${view}&debug`);
      await expect.poll(() => readProbe(page)).not.toBeNull();
      const cdp = await context.newCDPSession(page);
      await cdp.send('Performance.enable');
      const taskSeconds = async (): Promise<number> => {
        const { metrics } = await cdp.send('Performance.getMetrics');
        return metrics.find((m) => m.name === 'TaskDuration')?.value ?? NaN;
      };
      await page.waitForTimeout(5000);
      await page.evaluate(() => {
        const w = window as unknown as { __total: number[]; __interval: number[] };
        w.__total = [];
        w.__interval = [];
        new PerformanceObserver((list) => {
          for (const e of list.getEntries()) if (e.name === 'frame:total') w.__total.push(e.duration);
          performance.clearMeasures();
        }).observe({ entryTypes: ['measure'] });
        let last = 0;
        const step = (now: number): void => {
          if (last > 0) w.__interval.push(now - last);
          last = now;
          requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      });
      // No synthetic input: a key press would switch the page out of touch mode. The bots keep playing.
      const before = await probe(page);
      const task0 = await taskSeconds();
      await page.waitForTimeout(RUN_MS);
      const task1 = await taskSeconds();
      const after = await probe(page);
      const data = await page.evaluate(() => {
        const w = window as unknown as { __total: number[]; __interval: number[] };
        const canvas = document.querySelector<HTMLCanvasElement>('#game')!;
        return {
          total: w.__total,
          interval: w.__interval,
          width: canvas.width,
          height: canvas.height,
          touch: document.documentElement.classList.contains('touch'),
        };
      });
      const at = (v: number[], q: number): number => {
        const s = [...v].sort((a, b) => a - b);
        return Math.round((s[Math.min(s.length - 1, Math.floor(s.length * q))] ?? NaN) * 100) / 100;
      };
      const result = {
        name,
        css: `${d.width}x${d.height} @${d.dpr}`,
        canvas: `${data.width}x${data.height}`,
        megapixels: Math.round((data.width * data.height) / 1e4) / 100,
        effectiveDpr: Math.round((data.width / d.width) * 100) / 100,
        backend: after.render.backend,
        fps: Math.round(data.interval.length / (RUN_MS / 1000)),
        totalMs: { p50: at(data.total, 0.5), p95: at(data.total, 0.95), p99: at(data.total, 0.99) },
        intervalMs: { p95: at(data.interval, 0.95), p99: at(data.interval, 0.99) },
        busyMsPerFrame: Math.round(((task1 - task0) / data.interval.length) * 1e6) / 1000,
        ticks: after.tick - before.tick,
      };
      mkdirSync('test-results-perf', { recursive: true });
      writeFileSync(`test-results-perf/${name}.json`, `${JSON.stringify(result, null, 2)}\n`);
      console.log(
        `${name}: canvas ${result.canvas} (${result.megapixels} MP, dpr ${result.effectiveDpr}), fps ${result.fps}, ` +
          `total p50/p95/p99 ${result.totalMs.p50}/${result.totalMs.p95}/${result.totalMs.p99} ms, ` +
          `frame gap p99 ${result.intervalMs.p99} ms, busy ${result.busyMsPerFrame} ms/frame`,
      );
      expect(data.touch).toBe(true);
      expect(errors).toEqual([]);
      await context.close();
    });
  }
}
