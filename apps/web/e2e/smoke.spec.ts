// T7 (docs/specs/client.md §14): every tier with every renderer starts without errors, draws its
// first frame in under 3 s (the engine asserts the render contract on it), keeps ticking, takes
// input, and survives a hidden tab: no ticks while hidden, no catch-up and a snap on return. The
// hidden tab here is `document.hidden` overridden (rAF keeps running); hidden.spec.ts hides a tab for real.
import { expect, test, type Page } from '@playwright/test';

import { VIEWS, collectErrors, gameUrl, probe, readProbe, type Tier } from './game';

const TIERS: readonly Tier[] = ['A', 'B', 'D'];
const FIRST_FRAME_MS = 3000;
const HIDDEN_MS = 4000;
const TICK_HZ = 60;

/** Hides the page the way the engine sees it. */
async function setHidden(page: Page, hidden: boolean): Promise<void> {
  await page.evaluate((h) => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => h });
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => (h ? 'hidden' : 'visible') });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
}

/** Records every RESYNC frame the probe shows, once per rAF. */
async function watchResync(page: Page): Promise<void> {
  await page.evaluate(() => {
    const w = window as unknown as { __resyncs: number[]; __game: { read(): { resync: boolean; tick: number } } };
    w.__resyncs = [];
    const step = (): void => {
      const p = w.__game.read();
      if (p.resync && w.__resyncs.at(-1) !== p.tick) w.__resyncs.push(p.tick);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
}

const resyncs = (page: Page): Promise<number[]> =>
  page.evaluate(() => (window as unknown as { __resyncs: number[] }).__resyncs);

for (const tier of TIERS) {
  for (const view of VIEWS) {
    test(`tier ${tier}, ${view}`, async ({ page }, info) => {
      const errors = collectErrors(page);
      const started = Date.now();
      await page.goto(gameUrl(tier, view));
      await expect.poll(() => readProbe(page), { timeout: 10_000, intervals: [20] }).not.toBeNull();
      const firstFrameMs = Date.now() - started;
      info.annotations.push({ type: 'first-frame-ms', description: String(firstFrameMs) });
      console.log(`tier ${tier} ${view}: first frame ${firstFrameMs} ms`);
      expect(firstFrameMs).toBeLessThan(FIRST_FRAME_MS);

      const isolated = await page.evaluate(() => globalThis.crossOriginIsolated);
      expect(isolated).toBe(tier !== 'B');

      await page.waitForTimeout(2000);
      const a = await probe(page);
      await page.waitForTimeout(2000);
      const b = await probe(page);
      expect(a.tier).toBe(tier);
      const backend = view === '3d-webgpu' ? 'webgpu' : 'webgl2';
      expect(b.render.backend).toContain(backend);
      // 2 s of ticks, with room for the probe reads themselves.
      expect(b.tick - a.tick).toBeGreaterThan(TICK_HZ * 1.7);
      expect(b.tick - a.tick).toBeLessThan(TICK_HZ * 2.5);
      expect(b.total).toBeGreaterThan(50_000);
      expect(b.visible).toBeGreaterThan(0);
      expect(b.render.drawCalls).toBeGreaterThan(0);

      // Input reaches the sim: holding D moves the own player to +x.
      await page.keyboard.down('KeyD');
      await page.waitForTimeout(700);
      await page.keyboard.up('KeyD');
      const moved = await probe(page);
      expect(moved.playerX, 'player x after holding D').toBeGreaterThan(b.playerX + 0.5);

      const end = await probe(page);
      expect(end.perf.torn, 'torn acquires').toBe(0);
      expect(end.perf.tornDraws, 'slots changed during a draw').toBe(0);
      expect(await page.locator('#fatal').count()).toBe(0);
      expect(errors).toEqual([]);
      await page.screenshot({ path: info.outputPath(`${tier}-${view}.png`) });
    });
  }

  // 30 Hz ticks: the RESYNC frame is `curr` for one tick, so a 60 Hz rAF cannot step over it. (At
  // 60 Hz a late frame can; it is then `prev`, and still nothing interpolates across the pause.)
  test(`tier ${tier}, hidden tab pauses and resumes`, async ({ page }) => {
    const hz = 30;
    const errors = collectErrors(page);
    await page.goto(gameUrl(tier, '3d-webgpu', `hz=${hz}`));
    await expect.poll(() => readProbe(page)).not.toBeNull();
    await page.waitForTimeout(1500);

    await watchResync(page);
    const before = await probe(page);
    await setHidden(page, true);
    await page.waitForTimeout(300);
    const paused = await probe(page);
    await page.waitForTimeout(HIDDEN_MS);
    const stillPaused = await probe(page);
    expect(stillPaused.tick, 'no ticks while hidden').toBe(paused.tick);
    const resyncsBefore = (await resyncs(page)).length;
    await setHidden(page, false);
    await page.waitForTimeout(1000);
    const after = await probe(page);
    expect(after.tick, 'ticks again').toBeGreaterThan(stillPaused.tick + hz * 0.6);
    // 0.3 s before the pause took effect + 1 s after: far below the 4 s hidden.
    expect(after.tick - before.tick, 'no catch-up').toBeLessThan(hz * 2.2);
    expect((await resyncs(page)).length, 'a RESYNC frame after return').toBeGreaterThan(resyncsBefore);
    expect(after.perf.ticksDropped, 'paused, not dropped').toBe(before.perf.ticksDropped);
    // The time hidden is not counted as a frame interval.
    expect(after.perf.frameP95).toBeLessThan(100);
    expect(after.perf.torn).toBe(0);
    expect(await page.locator('#fatal').count()).toBe(0);
    expect(errors).toEqual([]);
  });

  test(`tier ${tier}, a page that starts hidden does not tick`, async ({ page }) => {
    await page.addInitScript(() => {
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    });
    await page.goto(gameUrl(tier, '3d-webgl2'));
    await expect.poll(() => readProbe(page)).not.toBeNull();
    await page.waitForTimeout(500);
    const a = await probe(page);
    await page.waitForTimeout(1500);
    expect((await probe(page)).tick).toBe(a.tick);
    await setHidden(page, false);
    await page.waitForTimeout(1000);
    expect((await probe(page)).tick).toBeGreaterThan(a.tick + 30);
  });
}

// A WebGPU backend that fails without throwing (the suspected cause of the blank 3D view on iOS)
// must not reach the game: the 3D renderer draws a test frame first and falls back to WebGL2.
// The DOM lib has no WebGPU types; these are the parts patched.
interface WebGpuGlobals {
  GPURenderPassEncoder: { prototype: { draw(): void; drawIndexed(): void } };
  GPUDevice: { prototype: { createRenderPipeline(descriptor: { vertex: object }): unknown } };
}

const BROKEN_WEBGPU = {
  // Draw calls that do nothing: no error anywhere, only a blank canvas.
  'draws nothing': () => {
    const pass = (globalThis as unknown as WebGpuGlobals).GPURenderPassEncoder.prototype;
    pass.draw = () => {};
    pass.drawIndexed = () => {};
  },
  // An invalid pipeline: only a validation error on the device.
  'rejects pipelines': () => {
    const device = (globalThis as unknown as WebGpuGlobals).GPUDevice.prototype;
    const create = device.createRenderPipeline;
    device.createRenderPipeline = function (descriptor) {
      return create.call(this, { ...descriptor, vertex: { ...descriptor.vertex, entryPoint: 'missing' } });
    };
  },
} as const;

for (const [failure, sabotage] of Object.entries(BROKEN_WEBGPU)) {
  test(`WebGPU that ${failure} falls back to WebGL2`, async ({ page }) => {
    const warnings: string[] = [];
    page.on('console', (m) => {
      if (m.type() === 'warning') warnings.push(m.text());
    });
    await page.addInitScript(sabotage);
    await page.goto(gameUrl('A', '3d-webgpu'));
    await expect.poll(() => readProbe(page), { timeout: 15_000 }).not.toBeNull();
    await page.waitForTimeout(500);
    const p = await probe(page);
    expect(p.render.backend).toBe('webgl2');
    expect(p.render.drawCalls).toBeGreaterThan(0);
    expect(warnings.join('\n')).toContain('using WebGL2');
    expect(await page.locator('#fatal').count()).toBe(0);
  });
}
