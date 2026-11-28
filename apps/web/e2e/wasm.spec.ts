// T8, worker budgets (§0.2): `World::tick` and `write_snapshot` in wasm, timed one by one in Chrome.
// The engine only reports the whole worker tick, so the built module (packages/sim-wasm/pkg) is
// served into the isolated page (5 µs timer) and stepped there, with the shipped Sim's defaults.
import { mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { expect, test } from '@playwright/test';

const PKG = fileURLToPath(new URL('../../../packages/sim-wasm/pkg/', import.meta.url));
const TICKS = 3000;

test('wasm tick and write_snapshot at 50k', async ({ page }) => {
  await page.route('**/__sim/*', (route) => {
    const file = route.request().url().split('/').pop()!;
    return route.fulfill({
      path: `${PKG}${file}`,
      contentType: file.endsWith('.wasm') ? 'application/wasm' : 'text/javascript',
      headers: { 'cross-origin-resource-policy': 'same-origin' },
    });
  });
  await page.goto('/?deco=0&renderer=2d');
  const result = await page.evaluate(async (ticks) => {
    interface Sim {
      step(): void;
      write_snapshot(x: number, y: number, w: number, h: number, flags: number): void;
    }
    const url = '/__sim/sim.js';
    const raw = (await import(url)) as {
      default(): Promise<unknown>;
      Sim: new (lo: number, hi: number, hz: number, deco: number, bots: number) => Sim;
    };
    await raw.default();
    const out: Record<string, Record<string, number>> = {};
    // Cull rect half extents: about the gameplay camera, and the whole arena (everything visible).
    for (const [name, half] of [
      ['play', 30],
      ['arena', 1e9],
    ] as const) {
      const sim = new raw.Sim(1, 0, 60, 50_000, 0xfe);
      const step: number[] = [];
      const snap: number[] = [];
      for (let i = 0; i < ticks + 200; i++) {
        const t0 = performance.now();
        sim.step();
        const t1 = performance.now();
        sim.write_snapshot(0, 0, half, half, 0);
        const t2 = performance.now();
        // The first ticks run before the module is optimized.
        if (i >= 200) {
          step.push(t1 - t0);
          snap.push(t2 - t1);
        }
      }
      const dist = (v: number[]): number[] => {
        v.sort((a, b) => a - b);
        const mean = v.reduce((a, b) => a + b, 0) / v.length;
        return [mean, v[Math.floor(v.length * 0.5)]!, v[Math.floor(v.length * 0.95)]!, v.at(-1)!];
      };
      const [sm, s50, s95, sx] = dist(step);
      const [wm, w50, w95, wx] = dist(snap);
      out[name] = {
        stepMean: sm!,
        stepP50: s50!,
        stepP95: s95!,
        stepMax: sx!,
        snapMean: wm!,
        snapP50: w50!,
        snapP95: w95!,
        snapMax: wx!,
      };
    }
    return out;
  }, TICKS);
  mkdirSync('test-results-perf', { recursive: true });
  writeFileSync('test-results-perf/wasm.json', `${JSON.stringify(result, null, 2)}\n`);
  for (const [name, r] of Object.entries(result)) {
    console.log(
      `wasm ${name}: ${Object.entries(r)
        .map(([k, v]) => `${k} ${v.toFixed(3)}`)
        .join(', ')} ms`,
    );
    expect.soft(r.stepP95, 'World::tick ≤ 3 ms').toBeLessThanOrEqual(3);
    expect.soft(r.snapP95, 'write_snapshot ≤ 1 ms').toBeLessThanOrEqual(1);
  }
});
