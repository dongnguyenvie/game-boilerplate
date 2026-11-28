// CDP sampling heap profile of a page's main thread (collected objects included), by allocating
// function. What heap.spec.ts and netheap.spec.ts share.
import type { CDPSession, Page } from '@playwright/test';

export interface ProfileNode {
  callFrame: { functionName: string; url: string; lineNumber: number; columnNumber?: number };
  selfSize: number;
  children: ProfileNode[];
}

export interface Allocator {
  at: string;
  bytes: number;
}

/** `ALLOC_STACK=n` keys every allocator by its n callers too, to tell call sites apart. */
const STACK = Number(process.env.ALLOC_STACK ?? 0);

export function allocators(head: ProfileNode): Allocator[] {
  const by = new Map<string, number>();
  const walk = (n: ProfileNode, chain: string[]): void => {
    const f = n.callFrame;
    const file = f.url.split('/').pop() ?? '';
    const own = f.url ? `${f.functionName || '(anonymous)'} ${file}:${f.lineNumber + 1}` : '';
    // Native frames (no url) are charged to the script function that called them.
    const at = own || `${f.functionName || '(native)'} ← ${chain[0] ?? '(root)'}`;
    const key = STACK > 0 ? [at, ...chain.slice(own ? 0 : 1, STACK + (own ? 0 : 1))].join(' ← ') : at;
    if (n.selfSize > 0) by.set(key, (by.get(key) ?? 0) + n.selfSize);
    const next = own ? [own, ...chain] : chain;
    for (const c of n.children) walk(c, next);
  };
  walk(head, []);
  return [...by].map(([at, bytes]) => ({ at, bytes })).sort((a, b) => b.bytes - a.bytes);
}

export const countFrames = (page: Page): Promise<void> =>
  page.evaluate(() => {
    const w = window as unknown as { __frames: number };
    w.__frames = 0;
    const step = (): void => {
      w.__frames++;
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });

export const frames = (page: Page): Promise<number> =>
  page.evaluate(() => (window as unknown as { __frames: number }).__frames);

export interface AllocProfile {
  frames: number;
  bytesPerFrame: number;
  list: Allocator[];
}

/** Profiles `ms` of the page; call `countFrames` first. */
export async function profileAllocations(page: Page, cdp: CDPSession, ms: number): Promise<AllocProfile> {
  const first = await frames(page);
  await cdp.send('HeapProfiler.startSampling', {
    samplingInterval: Number(process.env.ALLOC_INTERVAL ?? 1024),
    includeObjectsCollectedByMajorGC: true,
    includeObjectsCollectedByMinorGC: true,
  });
  await page.waitForTimeout(ms);
  const { profile } = await cdp.send('HeapProfiler.stopSampling');
  const drawn = (await frames(page)) - first;
  const list = allocators(profile.head as ProfileNode);
  const total = list.reduce((a, b) => a + b.bytes, 0);
  return { frames: drawn, bytesPerFrame: Math.round(total / drawn), list };
}
