// The online play path in one real browser against a real game node: bytes allocated per frame by
// function, DOM mutations per second and main-thread task time. Tier D runs the sim and the socket
// (`NetClient`, `NetSim`) on the page's thread, so its profile covers the receive path; tier A shows
// what the page itself does online (input, HUD, net overlay). Skipped without a node:
//
//   ONLINE_GAME=ws://127.0.0.1:47000/play pnpm --filter web exec playwright test --project=online netheap
//
// with `rb_bin_game` started as docs/performance.md says ("Client: online path").
import { randomBytes } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';

import { expect, test } from '@playwright/test';

import { countFrames, profileAllocations } from './alloc';
import { collectErrors } from './game';
import { API_BASE, mockMatchApi } from './net-stack';
import { ISOLATED } from '../playwright.config';

const GAME = process.env.ONLINE_GAME ?? '';
const WARMUP_MS = Number(process.env.WARMUP_MS ?? 20_000);
const PROFILE_MS = 20_000;
const TOP = Number(process.env.ALLOC_TOP ?? 25);

test.skip(!GAME, 'ONLINE_GAME names a running game node');
test.use({ viewport: { width: 1920, height: 1080 } });

for (const tier of ['A', 'D'] as const) {
  for (const view of ['renderer=2d', 'backend=webgl2'] as const) {
    const name = `net-${tier}-${view === 'renderer=2d' ? '2d' : '3d-webgl2'}`;
    test(name, async ({ page }) => {
      test.setTimeout(180_000);
      const errors = collectErrors(page);
      await mockMatchApi(page, GAME, randomBytes(16), 0);
      const query = ['online', view, `api=${API_BASE}`, 'token=perf', tier === 'D' ? 'tier=D' : ''];
      await page.goto(`${ISOLATED}/?${query.filter(Boolean).join('&')}`);
      await page.getByRole('button', { name: 'Quick match' }).click();
      await expect(page.locator('#net-stats')).toContainText('net running', { timeout: 20_000 });
      await page.keyboard.down('Space');
      await page.keyboard.down('KeyA');
      await page.waitForTimeout(WARMUP_MS);

      const cdp = await page.context().newCDPSession(page);
      await cdp.send('HeapProfiler.enable');
      await cdp.send('Performance.enable');
      const taskSeconds = async (): Promise<number> => {
        const { metrics } = await cdp.send('Performance.getMetrics');
        return metrics.find((m) => m.name === 'TaskDuration')?.value ?? NaN;
      };
      await countFrames(page);
      const task0 = await taskSeconds();
      const profile = await profileAllocations(page, cdp, PROFILE_MS);
      const busyMsPerFrame = ((await taskSeconds()) - task0) * (1000 / profile.frames);

      // DOM writes, counted apart from the profile (the observer allocates).
      const mutations = await page.evaluate(async (ms) => {
        const by: Record<string, number> = {};
        const observer = new MutationObserver((records) => {
          for (const r of records) {
            const el = r.target instanceof Element ? r.target : r.target.parentElement;
            const key = `${el?.closest('[id]')?.id ?? el?.className ?? '?'} ${r.type} ${r.attributeName ?? ''}`.trim();
            by[key] = (by[key] ?? 0) + 1;
          }
        });
        observer.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
        await new Promise((r) => setTimeout(r, ms));
        observer.disconnect();
        return by;
      }, 10_000);

      await expect(page.locator('#net-stats')).toContainText('net running');
      const result = {
        name,
        frames: profile.frames,
        allocBytesPerFrame: profile.bytesPerFrame,
        busyMsPerFrame: Math.round(busyMsPerFrame * 1000) / 1000,
        mutationsPer10s: mutations,
        netText: await page.locator('#net-stats').innerText(),
        top: profile.list.slice(0, TOP).map((a) => ({ at: a.at, bytesPerFrame: Math.round(a.bytes / profile.frames) })),
      };
      mkdirSync('test-results-perf', { recursive: true });
      writeFileSync(`test-results-perf/${name}.json`, `${JSON.stringify(result, null, 2)}\n`);
      console.log(
        `${name}: ${result.allocBytesPerFrame} B/frame, busy ${result.busyMsPerFrame} ms/frame, ` +
          `DOM mutations/10 s ${JSON.stringify(mutations)}\n` +
          result.top.map((a) => `    ${String(a.bytesPerFrame).padStart(6)} B/frame  ${a.at}`).join('\n'),
      );
      expect(errors).toEqual([]);
    });
  }
}
