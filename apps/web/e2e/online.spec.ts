// T10 (docs/specs/server.md §10): two browsers in one online match through the real stack: bins/api
// (phone sign-in, matchmaking, ticket), Redis as the game directory and bins/game. Each page's game
// connection goes through a TCP proxy that holds data 50 ms each way (100 ms RTT). Checks: a Dev duel at 60 Hz without
// visible snapping, a dropped socket that resumes the same session, and a 30 Hz state-sync arena.
// Needs the stack up (docs/performance.md, "Server"): ONLINE_API (…/v1) and ONLINE_API_LOG (the API
// log, where the stub SMS driver writes the codes). Skipped when they are unset.
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { connect, createServer, type AddressInfo, type Socket } from 'node:net';

import { expect, test, type Browser, type Page } from '@playwright/test';

import { collectErrors, gameUrl, probe } from './game';

const API = process.env.ONLINE_API ?? '';
const API_LOG = process.env.ONLINE_API_LOG ?? '';
const ONE_WAY_MS = 50;

test.skip(!API || !API_LOG, 'ONLINE_API and ONLINE_API_LOG name the running stack');

/**
 * Each sign-in comes from its own client address (the API runs with TRUST_PROXY_HOPS=1, like
 * crates/app/tests), so reruns stay under the per-IP SMS caps.
 */
const clientIp = `10.77.${Math.floor(Math.random() * 256)}.${Math.floor(Math.random() * 256)}`;

async function post(path: string, body: unknown, ip: string): Promise<Record<string, unknown>> {
  const res = await fetch(`${API}${path}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': ip },
    body: JSON.stringify(body),
  });
  const json = (await res.json()) as Record<string, unknown>;
  expect(res.ok, `${path}: ${res.status} ${JSON.stringify(json)}`).toBe(true);
  return json;
}

/** The code the stub SMS driver logged for `phone` after `seen` such lines. */
async function smsCode(phone: string, seen: number): Promise<string> {
  for (let i = 0; i < 100; i++) {
    // The log may be coloured: drop the ANSI codes first.
    const text = (await readFile(API_LOG, 'utf8')).replace(
      new RegExp(`${String.fromCharCode(27)}\\[[0-9;]*m`, 'g'),
      '',
    );
    const lines = text.split('\n').filter((l) => l.includes('sms (stub driver)') && l.includes(phone));
    const code = lines[seen]?.match(/body: (\d{6})/)?.[1];
    if (code) return code;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`no SMS code for ${phone} in ${API_LOG}`);
}

/** A new user signed in by phone OTP; returns the access token. */
async function signIn(): Promise<string> {
  const phone = `+8490${String(Math.floor(Math.random() * 1e7)).padStart(7, '0')}`;
  const ip = `${clientIp.slice(0, clientIp.lastIndexOf('.'))}.${Math.floor(Math.random() * 256)}`;
  const started = await post('/auth/phone-otp', { phone }, ip);
  const challengeId = (started.challenge as { challengeId: string }).challengeId;
  const code = await smsCode(phone, 0);
  const done = await post(
    '/auth/phone-otp/verify',
    {
      challengeId,
      code,
      device: { deviceId: randomUUID(), platform: 'WEB', deviceName: 'e2e' },
      consent: { termsVersion: '1', privacyVersion: '1' },
    },
    ip,
  );
  return (done.session as { accessToken: string }).accessToken;
}

interface Player {
  page: Page;
  errors: string[];
  /** Cuts the live game connection (no close frame), like a network drop. */
  drop: () => void;
  close: () => Promise<void>;
}

/**
 * A TCP proxy to the game node that holds every chunk ONE_WAY_MS each way (the socket is opened in
 * the sim worker, where Playwright's WebSocket routing does not reach).
 */
async function delayProxy(): Promise<{
  url: (target: string) => string;
  drop: () => void;
  close: () => Promise<void>;
}> {
  let target: URL | null = null;
  const live = new Set<Socket>();
  const server = createServer((client) => {
    const t = target as URL;
    const up = connect(Number(t.port), t.hostname);
    live.add(client).add(up);
    const pipe = (from: Socket, to: Socket): void => {
      from.on('data', (d) => setTimeout(() => to.destroyed || to.write(d), ONE_WAY_MS));
      from.on('close', () => setTimeout(() => to.destroy(), ONE_WAY_MS));
      from.on('error', () => to.destroy());
    };
    pipe(client, up);
    pipe(up, client);
    client.on('close', () => live.delete(client));
    up.on('close', () => live.delete(up));
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  const port = (server.address() as AddressInfo).port;
  return {
    url: (serverUrl) => {
      const u = new URL(serverUrl);
      target ??= new URL(serverUrl);
      u.hostname = '127.0.0.1';
      u.port = String(port);
      return u.toString();
    },
    drop: () => {
      for (const s of live) s.destroy();
    },
    close: () => {
      for (const s of live) s.destroy();
      return new Promise((r) => server.close(() => r()));
    },
  };
}

/** A fresh context for a new user; its tickets point at a delay proxy in front of the game node. */
async function open(browser: Browser, extra: string, tier: 'A' | 'B' = 'A'): Promise<Player> {
  const token = await signIn();
  const proxy = await delayProxy();
  const context = await browser.newContext();
  const page = await context.newPage();
  const errors = collectErrors(page);
  // Poll (`match.serverUrl`) and rejoin (`serverUrl`) answers.
  await page.route(/\/matchmaking\//, async (route) => {
    const res = await route.fetch();
    const text = await res.text();
    const body = text.replace(/"serverUrl":"([^"]+)"/g, (_, u: string) => `"serverUrl":"${proxy.url(u)}"`);
    await route.fulfill({ response: res, body });
  });
  const q = `online&token=${encodeURIComponent(token)}&api=${encodeURIComponent(API)}${extra}`;
  await page.goto(gameUrl(tier, '2d', q));
  return {
    page,
    errors,
    drop: proxy.drop,
    close: async () => {
      await context.close();
      await proxy.close();
    },
  };
}

const netText = (page: Page): Promise<string> => page.locator('#net-stats').innerText();

async function waitRunning(page: Page, timeout = 20_000): Promise<void> {
  await expect.poll(() => netText(page).catch(() => ''), { timeout }).toMatch(/^net running/m);
}

/** Records the snapshot tick and the x of `slot` (the own player by default) every frame from now on. */
async function watchX(page: Page, slot?: number): Promise<void> {
  await page.evaluate((slot) => {
    const w = window as unknown as {
      __xs: [number, number][];
      __game: { read(): { tick: number; playerX: number; playersX: number[] } | null };
    };
    w.__xs = [];
    const step = (): void => {
      const p = w.__game.read();
      if (p) w.__xs.push([p.tick, slot === undefined ? p.playerX : (p.playersX[slot] ?? 0)]);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }, slot);
}

type Trace = [number, number][];

async function trace(page: Page): Promise<Trace> {
  return page.evaluate(() => (window as unknown as { __xs: Trace }).__xs);
}

/** Players this close (in x) can touch: a collision with the other, mispredicted player moves the own one. */
const CONTACT = 2;

/**
 * The own player's step per sim tick between frames that saw a new tick (`playerX` is the snapshot
 * pose, so a frame sees 0, 1 or 2 new ticks): the p90 while moving, and the steps over 3× it, a
 * visible snap. Steps while the other player is within CONTACT are counted apart: a collision with
 * a remote player predicted one RTT late is a rollback correction by design (§5.10), not a fault of
 * the own prediction.
 */
function snaps(own: Trace, other: Trace): { frames: number; p90: number; max: number; snaps: number; contact: number } {
  const near = new Map(other.map(([t, x]) => [t, x]));
  const steps: { v: number; contact: boolean }[] = [];
  for (let i = 1; i < own.length; i++) {
    const [t, x] = own[i] as [number, number];
    const [t0, x0] = own[i - 1] as [number, number];
    if (t <= t0) continue;
    const ox = near.get(t) ?? near.get(t0);
    steps.push({ v: Math.abs(x - x0) / (t - t0), contact: ox !== undefined && Math.abs(ox - x) < CONTACT });
  }
  const moving = steps
    .filter((s) => s.v > 1e-6 && !s.contact)
    .map((s) => s.v)
    .sort((a, b) => a - b);
  const p90 = moving[Math.floor(moving.length * 0.9)] ?? 0;
  const max = moving.at(-1) ?? 0;
  const big = steps.filter((s) => s.v > 3 * p90);
  return {
    frames: own.length,
    p90,
    max,
    snaps: big.filter((s) => !s.contact).length,
    contact: big.filter((s) => s.contact).length,
  };
}

/**
 * Holds right and left in turns for `ms`, mirrored on every other page, so the two duel spawns
 * (~30 apart) never touch.
 */
async function move(pages: Page[], ms: number): Promise<void> {
  const keys = ['KeyD', 'KeyA'];
  for (let t = 0, k = 0; t < ms; t += 1500, k++) {
    const key = (i: number): string => keys[(k + i) % 2] as string;
    await Promise.all(pages.map((p, i) => p.keyboard.down(key(i))));
    await new Promise((r) => setTimeout(r, 1500));
    await Promise.all(pages.map((p, i) => p.keyboard.up(key(i))));
  }
}

/** Ticks per second the page shows over `ms`. */
async function tickRate(page: Page, ms: number): Promise<number> {
  const a = (await probe(page)).tick;
  await new Promise((r) => setTimeout(r, ms));
  const b = (await probe(page)).tick;
  return ((b - a) * 1000) / ms;
}

test.describe.configure({ mode: 'serial', timeout: 180_000 });

test('dev duel: two browsers (tiers A and B), one match at 100 ms RTT, no visible snapping, then a resumed session', async ({
  browser,
}) => {
  const a = await open(browser, '');
  const b = await open(browser, '', 'B');
  await Promise.all([a, b].map((p) => p.page.getByRole('button', { name: 'Dev duel' }).click()));
  await Promise.all([a, b].map((p) => waitRunning(p.page)));
  const [ta, tb] = await Promise.all([netText(a.page), netText(b.page)]);
  const slots = [ta, tb].map((t) => t.match(/slot (\d+)/)?.[1]);
  expect([...slots].sort()).toEqual(['0', '1']);
  for (const t of [ta, tb]) expect(t).toContain('60 Hz');
  expect((await probe(a.page)).tier).toBe('A');
  expect((await probe(b.page)).tier).toBe('B');

  // Let the RTT estimate and the lead settle, then move both players.
  await new Promise((r) => setTimeout(r, 2000));
  await Promise.all([a, b].map((p) => watchX(p.page)));
  await move([a.page, b.page], 6000);
  const traces = [await trace(a.page), await trace(b.page)];
  for (const [i, p] of [a, b].entries()) {
    const s = snaps(traces[i] as Trace, traces[1 - i] as Trace);
    const text = await netText(p.page);
    console.log(
      `duel ${text.split('\n').join(' | ')} | frames ${s.frames} step p90 ${s.p90.toFixed(4)}/tick max ${s.max.toFixed(4)}/tick snaps ${s.snaps} (contact corrections ${s.contact})`,
    );
    const rtt = Number(text.match(/rtt ([\d.]+) ms/)?.[1]);
    expect(rtt, 'RTT through the delayed socket').toBeGreaterThan(90);
    expect(rtt).toBeLessThan(160);
    expect(text).toMatch(/resyncs 0/);
    expect(s.frames).toBeGreaterThan(200);
    expect(s.p90, 'the own player moved').toBeGreaterThan(0.05);
    expect(s.snaps, 'frames where the own player jumps over 3× its normal step').toBe(0);
  }

  // Each page sees the other player move.
  await Promise.all([a, b].map((p, i) => watchX(p.page, 1 - Number(slots[i]))));
  await move([a.page, b.page], 1500);
  for (const p of [a, b]) {
    const xs = (await trace(p.page)).map(([, x]) => x);
    const span = Math.max(...xs) - Math.min(...xs);
    expect(span, 'the other player moved on this page').toBeGreaterThan(1);
  }

  // Resume: drop b's socket without a close frame from the server; the page rejoins the same match.
  const tickBefore = (await probe(b.page)).tick;
  b.drop();
  await expect.poll(() => netText(b.page), { timeout: 5_000 }).toMatch(/reconnecting \(1\/4\)/);
  await waitRunning(b.page, 15_000);
  const after = await netText(b.page);
  console.log(`resumed ${after.split('\n').join(' | ')}`);
  expect(after).not.toMatch(/reconnecting/);
  expect((await probe(b.page)).tick, 'the same session keeps counting').toBeGreaterThan(tickBefore);
  // The other player saw no break.
  expect(await netText(a.page)).toMatch(/^net running/m);
  // Stalls while the link was down (prediction capped at max_predict) are expected; none after.
  const stalls = (t: string): number => Number(t.match(/stalls (\d+)/)?.[1]);
  await move([a.page, b.page], 1500);
  expect(await tickRate(b.page, 2000)).toBeGreaterThan(50);
  const settled = await netText(b.page);
  console.log(`resumed+3.5s ${settled.split('\n').join(' | ')}`);
  expect(stalls(settled), 'stalls after the resume').toBe(stalls(after));
  // The lead shown right after the resume is the room's window over the resent backlog.
  const lead = Number(settled.match(/lead (-?[\d.]+)\//)?.[1]);
  expect(Math.abs(lead), 'lead back near its target 3.5 s after the resume').toBeLessThan(8);

  for (const p of [a, b]) expect(p.errors).toEqual([]);
  await Promise.all([a, b].map((p) => p.close()));
});

test('arena8-sync: state sync at 30 Hz in the browser', async ({ browser }) => {
  const a = await open(browser, '&mode=arena8-sync');
  const b = await open(browser, '&mode=arena8-sync');
  await Promise.all([a, b].map((p) => p.page.getByRole('button', { name: 'Quick match' }).click()));
  // Two players form an arena after its 10 s wait.
  await Promise.all([a, b].map((p) => waitRunning(p.page, 40_000)));
  await move([a.page, b.page], 3000);
  for (const p of [a, b]) {
    const text = await netText(p.page);
    console.log(`sync ${text.split('\n').join(' | ')}`);
    expect(text).toContain('30 Hz');
    expect(text).toMatch(/resyncs 0/);
    const rate = await tickRate(p.page, 3000);
    console.log(`sync tick rate ${rate.toFixed(1)}/s`);
    expect(rate).toBeGreaterThan(27);
    expect(rate).toBeLessThan(33);
    expect(p.errors).toEqual([]);
  }
  await Promise.all([a, b].map((p) => p.close()));
});
