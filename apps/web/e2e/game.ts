// What the specs share: opening the game with `?debug`, reading its probe and collecting page errors.
import { expect, type Page } from '@playwright/test';

import { ISOLATED, NOT_ISOLATED } from '../playwright.config';

export type Tier = 'A' | 'B' | 'D';
export type View = '3d-webgpu' | '3d-webgl2' | '2d';

export const VIEWS: readonly View[] = ['3d-webgpu', '3d-webgl2', '2d'];

const VIEW_QUERY: Record<View, string> = {
  '3d-webgpu': 'backend=webgpu',
  '3d-webgl2': 'backend=webgl2',
  '2d': 'renderer=2d',
};

/** `window.__game.read()` (apps/web/src/app/start.ts). */
export interface Probe {
  tier: Tier;
  tick: number;
  resync: boolean;
  visible: number;
  total: number;
  playerX: number;
  playersX: number[];
  render: { drawCalls: number; triangles: number; uploadMs: number; backend: string };
  perf: {
    fps: number;
    frameP50: number;
    frameP95: number;
    acquireMs: number;
    drawMs: number;
    tickUsAvg: number;
    tickUsMax: number;
    ticksDropped: number;
    snapsSkipped: number;
    torn: number;
    stale: number;
    eventsLost: number;
    inputDropped: number;
    tornDraws: number;
  };
}

/** Tier B needs the page without COOP/COEP; A and D run on the isolated one. */
export function gameUrl(tier: Tier, view: View, extra = '', debug = true): string {
  const base = tier === 'B' ? NOT_ISOLATED : ISOLATED;
  // A picks itself on the isolated page and B on the other one: no ?tier, so detection is tested too.
  const query = [VIEW_QUERY[view], tier === 'D' ? 'tier=D' : '', debug ? 'debug' : '', extra];
  return `${base}/?${query.filter(Boolean).join('&')}`;
}

/** Console errors, uncaught exceptions and failed requests, as they arrive. */
export function collectErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(`console: ${m.text()} ${m.location().url}`);
  });
  page.on('pageerror', (e) => errors.push(`pageerror: ${e.message}`));
  page.on('requestfailed', (r) => errors.push(`requestfailed: ${r.url()}`));
  return errors;
}

export function readProbe(page: Page): Promise<Probe | null> {
  return page.evaluate(() => (window as unknown as { __game?: { read(): Probe | null } }).__game?.read() ?? null);
}

export async function probe(page: Page): Promise<Probe> {
  const p = await readProbe(page);
  expect(p, 'the game probe').not.toBeNull();
  return p as Probe;
}
