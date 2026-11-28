// Join latency (docs/performance.md, "Join latency"): Quick match to ticket and to the first `Running` net state, one
// solo player per run, so bots fill the room. Needs the online stack and AUTH_EMAIL_BYPASS=true on the API:
// ONLINE_API (…/v1). Env: RUNS (10), MODE (arena8), LATENCY_REPORT (a JSON file to write). Skipped without ONLINE_API.
// It reads only fetch timings and the net overlay, so the same file measures an older web build.
import { randomUUID } from 'node:crypto';
import { writeFile } from 'node:fs/promises';

import { expect, test } from '@playwright/test';

import { collectErrors, gameUrl } from './game';

const API = process.env.ONLINE_API ?? '';
const RUNS = Number(process.env.RUNS ?? 10);
const MODE = process.env.MODE ?? 'arena8';
const REPORT = process.env.LATENCY_REPORT ?? '';

test.skip(!API, 'ONLINE_API names the running stack');

/** What the page records, ms on its own clock. */
interface Marks {
  click: number;
  /** The POST that queued answered. */
  queued: number;
  /** The first answer with a ticket arrived. */
  ticket: number;
  /** The first net report (the socket is open and `Hello` is sent). */
  socket: number;
  running: number;
  /** Status requests sent up to the ticket. */
  polls: number;
}

/** Runs before the page's scripts: times the matchmaking fetches and watches the net overlay. */
function instrument(): void {
  const marks: Marks = { click: 0, queued: 0, ticket: 0, socket: 0, running: 0, polls: 0 };
  Object.assign(window, { __marks: marks });
  const real = window.fetch.bind(window);
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = input instanceof Request ? input.url : String(input);
    const matchmaking = url.includes('/matchmaking/requests');
    const method = init?.method ?? 'GET';
    if (matchmaking && method === 'GET' && !marks.ticket) marks.polls++;
    const res = await real(input, init);
    const at = performance.now();
    if (matchmaking && res.ok) {
      if (method === 'POST') marks.queued = at;
      else if (method === 'GET') {
        const body = (await res.clone().json()) as { match?: unknown };
        if (body.match && !marks.ticket) marks.ticket = at;
      }
    }
    return res;
  };
  new MutationObserver(() => {
    const text = document.getElementById('net-stats')?.textContent ?? '';
    if (!text) return;
    const now = performance.now();
    if (!marks.socket && text.includes('net ')) marks.socket = now;
    if (!marks.running && text.includes('net running')) marks.running = now;
  }).observe(document, { subtree: true, childList: true, characterData: true });
}

async function signIn(): Promise<string> {
  const res = await fetch(`${API}/auth/email-bypass`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      email: `latency-${randomUUID()}@example.com`,
      device: { deviceId: randomUUID(), platform: 'WEB' },
    }),
  });
  const json = (await res.json()) as { session?: { accessToken: string } };
  expect(res.ok, `sign-in: ${res.status} ${JSON.stringify(json)}`).toBe(true);
  return json.session?.accessToken ?? '';
}

const median = (v: number[]): number => {
  const s = [...v].sort((a, b) => a - b);
  const mid = s.length >> 1;
  return s.length % 2 ? (s[mid] as number) : ((s[mid - 1] as number) + (s[mid] as number)) / 2;
};

test.describe.configure({ timeout: 600_000 });

test(`join latency: ${MODE}, ${RUNS} solo runs`, async ({ browser }) => {
  const token = await signIn();
  const rows: Record<string, number>[] = [];
  for (let run = 0; run < RUNS; run++) {
    const context = await browser.newContext();
    const page = await context.newPage();
    const errors = collectErrors(page);
    await page.addInitScript(instrument);
    const q = `online&mode=${MODE}&token=${encodeURIComponent(token)}&api=${encodeURIComponent(API)}`;
    // The default renderer, as a player gets it.
    await page.goto(gameUrl('A', '3d-webgpu', q, false));
    await expect(page.getByRole('button', { name: 'Quick match' })).toBeVisible();
    // A random pause, so the click does not lock to the phase of any server timer.
    await page.waitForTimeout(300 + Math.random() * 2000);
    await page.evaluate(() => {
      const button = [...document.querySelectorAll('button')].find((b) => b.textContent === 'Quick match');
      (window as unknown as { __marks: Marks }).__marks.click = performance.now();
      button?.click();
    });
    await page.waitForFunction(() => (window as unknown as { __marks: Marks }).__marks.running > 0, null, {
      timeout: 30_000,
    });
    const m = await page.evaluate(() => (window as unknown as { __marks: Marks }).__marks);
    expect(errors).toEqual([]);
    const row = {
      queued: m.queued - m.click,
      ticket: m.ticket - m.click,
      socket: m.socket - m.click,
      running: m.running - m.click,
      boot: m.socket - m.ticket,
      join: m.running - m.socket,
      polls: m.polls,
    };
    rows.push(row);
    console.log(
      `run ${run + 1}: ${Object.entries(row)
        .map(([k, v]) => `${k} ${Math.round(v)}`)
        .join('  ')}`,
    );
    await context.close();
  }
  const summary = Object.fromEntries(
    Object.keys(rows[0] ?? {}).map((k) => {
      const v = rows.map((r) => r[k] as number);
      return [k, { median: Math.round(median(v)), min: Math.round(Math.min(...v)), max: Math.round(Math.max(...v)) }];
    }),
  );
  console.table(summary);
  if (REPORT) await writeFile(REPORT, JSON.stringify({ mode: MODE, runs: rows, summary }, null, 2));
});
