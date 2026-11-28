// Browser tests of docs/specs/client.md §14: T7 smoke (`pnpm test:e2e`) and T8 perf (`pnpm test:perf`);
// server spec T10 online (`pnpm test:online`).
// They run the production build in the installed Google Chrome, on the real GPU; how to rerun and the
// last numbers: docs/performance.md. Env: HEADED=1 (a visible window: vsync-paced, real hidden tabs).
import { defineConfig } from '@playwright/test';

/** Cross-origin isolated (tier A and D). */
export const ISOLATED = process.env.E2E_ISOLATED_URL ?? 'http://localhost:4173';
/** No COOP/COEP headers (tier B). */
export const NOT_ISOLATED = process.env.E2E_NOT_ISOLATED_URL ?? 'http://localhost:4174';

const server = (script: string, url: string) => ({
  command: `pnpm ${script} --port ${new URL(url).port} --strictPort`,
  url,
  reuseExistingServer: false,
});

export default defineConfig({
  testDir: 'e2e',
  // One GPU and one set of cores: parallel pages would distort every timing.
  workers: 1,
  fullyParallel: false,
  timeout: 120_000,
  reporter: [['list']],
  projects: [
    { name: 'smoke', testMatch: ['smoke.spec.ts', 'hidden.spec.ts'] },
    { name: 'perf', testMatch: ['perf.spec.ts', 'heap.spec.ts', 'wasm.spec.ts', 'mobile.spec.ts', 'startup.spec.ts'] },
    // T10 (server spec §10): needs the API, Redis and a game node running (online.spec.ts).
    // netheap.spec.ts needs only a game node (ONLINE_GAME).
    { name: 'online', testMatch: ['online.spec.ts', 'netheap.spec.ts'] },
    // Quick match to first Running tick, against the same stack (latency.spec.ts).
    { name: 'latency', testMatch: ['latency.spec.ts'] },
  ],
  use: {
    baseURL: ISOLATED,
    channel: 'chrome',
    headless: process.env.HEADED !== '1',
    viewport: { width: 1280, height: 720 },
    launchOptions: {
      args: ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist'].filter(
        (a) => process.platform === 'darwin' || a !== '--use-angle=metal',
      ),
    },
  },
  webServer: [server('preview', ISOLATED), server('preview:noisolation', NOT_ISOLATED)],
});
