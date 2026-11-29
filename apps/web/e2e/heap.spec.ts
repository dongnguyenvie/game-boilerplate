// T8, memory (docs/specs/client.md §14): tiers A and D at 50k entities, without ?debug (its probe
// and marks allocate). Two measures on the page's main thread:
//   1. the heap after a forced GC, every 5 s for 60 s after warm-up: no growth trend;
//   2. a 20 s sampling profile that keeps collected objects: bytes allocated per frame, by function,
//      held under a ceiling per renderer (§0.2 asks for 0; docs/performance.md lists what is left).
//      `ALLOC_TOP=30` prints more, `ALLOC_STACK=3` adds callers (alloc.ts);
//      `pnpm exec vite build --minify false` first makes the function names readable.
// Tier D runs the sim on this thread, so its profile includes the tick.
import { mkdirSync, writeFileSync } from 'node:fs';

import { expect, test, type CDPSession } from '@playwright/test';

import { countFrames, profileAllocations } from './alloc';
import { VIEWS, collectErrors, gameUrl } from './game';

const WARMUP_MS = 20_000;
const SAMPLE_EVERY_MS = 5_000;
const SAMPLES = 12;
const PROFILE_MS = 20_000;
/** A least-squares slope above this is a growth trend (1 MB per minute). */
const MAX_GROWTH_KB_PER_MIN = 1024;
/**
 * Bytes per frame, about 20 % above the worst tier measured with Chrome 157 and 158 (webgpu 835 and webgl2
 * 534 on 2026-11-28, 2d 369 on 2026-11-29). 3D was about 4,000 before three was patched and 2D about 1,400
 * before pixi.js was: a ceiling this low fails if a patch is lost. What is left is listed in
 * docs/performance.md. A shorter warm-up measures higher: V8 has not finished optimizing.
 */
const MAX_ALLOC_BYTES_PER_FRAME: Record<(typeof VIEWS)[number], number> = {
  '3d-webgpu': 1000,
  '3d-webgl2': 700,
  '2d': 450,
};
const TOP = Number(process.env.ALLOC_TOP ?? 10);

test.use({ viewport: { width: 1920, height: 1080 } });

async function heapKb(cdp: CDPSession): Promise<number> {
  await cdp.send('HeapProfiler.collectGarbage');
  const { usedSize } = await cdp.send('Runtime.getHeapUsage');
  return usedSize / 1024;
}

/** Growth per minute: the least-squares slope of the samples. */
function slopePerMin(values: number[]): number {
  const n = values.length;
  const mx = (n - 1) / 2;
  const my = values.reduce((a, b) => a + b, 0) / n;
  let num = 0;
  let den = 0;
  values.forEach((y, x) => {
    num += (x - mx) * (y - my);
    den += (x - mx) ** 2;
  });
  return (num / den) * (60_000 / SAMPLE_EVERY_MS);
}

for (const tier of ['A', 'D'] as const) {
  for (const view of VIEWS) {
    test(`heap ${tier}-${view}`, async ({ page }) => {
      test.setTimeout(180_000);
      const errors = collectErrors(page);
      await page.goto(gameUrl(tier, view, '', false));
      // Moving and firing for the whole run, with no input events inside the measured windows.
      await page.keyboard.down('Space');
      await page.keyboard.down('KeyA');
      await page.waitForTimeout(WARMUP_MS);

      const cdp = await page.context().newCDPSession(page);
      await cdp.send('HeapProfiler.enable');
      const heap: number[] = [];
      for (let i = 0; i < SAMPLES; i++) {
        await page.waitForTimeout(SAMPLE_EVERY_MS);
        heap.push(Math.round(await heapKb(cdp)));
      }

      await countFrames(page);
      const { frames: drawn, bytesPerFrame, list } = await profileAllocations(page, cdp, PROFILE_MS);

      const result = {
        name: `${tier}-${view}`,
        heapKb: heap,
        growthKbPerMin: Math.round(slopePerMin(heap)),
        frames: drawn,
        allocBytesPerFrame: bytesPerFrame,
        top: list.slice(0, TOP).map((a) => ({ at: a.at, bytesPerFrame: Math.round(a.bytes / drawn) })),
      };
      mkdirSync('test-results-perf', { recursive: true });
      writeFileSync(`test-results-perf/heap-${result.name}.json`, `${JSON.stringify(result, null, 2)}\n`);
      console.log(
        `heap ${result.name}: ${heap[0]} → ${heap.at(-1)} KB, slope ${result.growthKbPerMin} KB/min, ` +
          `${result.allocBytesPerFrame} B/frame\n` +
          result.top.map((a) => `    ${String(a.bytesPerFrame).padStart(6)} B/frame  ${a.at}`).join('\n'),
      );

      expect(drawn).toBeGreaterThan((PROFILE_MS / 1000) * 50);
      expect.soft(result.growthKbPerMin, 'heap growth, KB per minute').toBeLessThan(MAX_GROWTH_KB_PER_MIN);
      expect.soft(result.allocBytesPerFrame, 'bytes allocated per frame').toBeLessThan(MAX_ALLOC_BYTES_PER_FRAME[view]);
      expect(errors).toEqual([]);
    });
  }
}
