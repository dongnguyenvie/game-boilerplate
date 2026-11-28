// T8, hidden tab (docs/specs/client.md §8.8) with a tab Chrome really hides. Playwright keeps every
// page it controls "visible" (also minimized or covered), so this starts its own headed Chrome and
// drives it over plain CDP: opening a second tab hides the game's tab.
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { expect, test } from '@playwright/test';

import { ISOLATED } from '../playwright.config';

interface Reply {
  id?: number;
  result?: Record<string, unknown>;
  error?: { message: string };
}

/** A CDP client for the browser endpoint, with flattened sessions. */
async function connect(url: string) {
  const ws = new WebSocket(url);
  await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = reject;
  });
  let next = 0;
  const waiting = new Map<number, (r: Reply) => void>();
  ws.onmessage = (e) => {
    const m = JSON.parse(String(e.data)) as Reply;
    if (m.id !== undefined) waiting.get(m.id)?.(m);
  };
  return async <T = Record<string, unknown>>(method: string, params = {}, sessionId?: string): Promise<T> => {
    const id = ++next;
    const reply = new Promise<Reply>((resolve) => waiting.set(id, resolve));
    ws.send(JSON.stringify({ id, method, params, sessionId }));
    const r = await reply;
    if (r.error) throw new Error(`${method}: ${r.error.message}`);
    return r.result as T;
  };
}

interface State {
  visibility: string;
  tick: number;
  resync: boolean;
  ticksDropped: number;
  frameP95: number;
  torn: number;
}

test('a really hidden tab pauses and resumes', async () => {
  const profile = mkdtempSync(join(tmpdir(), 'game-hidden-'));
  const chrome = spawn(
    process.env.CHROME_PATH ?? systemChrome(),
    [
      `--user-data-dir=${profile}`,
      '--remote-debugging-port=0',
      '--no-first-run',
      '--no-default-browser-check',
      'about:blank',
    ],
    { stdio: 'ignore' },
  );
  try {
    let port: string[] = [];
    await expect(() => {
      port = readFileSync(join(profile, 'DevToolsActivePort'), 'utf8').split('\n');
      expect(port).toHaveLength(2);
    }).toPass({ timeout: 20_000 });
    const send = await connect(`ws://127.0.0.1:${port[0]}${port[1]}`);

    const attach = async (url: string): Promise<{ targetId: string; sessionId: string }> => {
      const { targetId } = await send<{ targetId: string }>('Target.createTarget', { url });
      const { sessionId } = await send<{ sessionId: string }>('Target.attachToTarget', { targetId, flatten: true });
      return { targetId, sessionId };
    };
    // 30 Hz: each tick's snapshot stays on screen for two frames, so a frame sees the RESYNC one.
    const game = await attach(`${ISOLATED}/?hz=30&debug`);
    const evaluate = async <T>(expression: string): Promise<T> => {
      const r = await send<{ result: { value: T } }>(
        'Runtime.evaluate',
        { expression, returnByValue: true, awaitPromise: true },
        game.sessionId,
      );
      return r.result.value;
    };
    const read = (): Promise<State> =>
      evaluate<State>(`(() => { const p = window.__game.read(); return { visibility: document.visibilityState,
        tick: p.tick, resync: p.resync, ticksDropped: p.perf.ticksDropped, frameP95: p.perf.frameP95, torn: p.perf.torn }; })()`);
    await expect
      .poll(() => evaluate<number>('window.__game?.read().tick ?? 0'), { timeout: 15_000 })
      .toBeGreaterThan(60);
    // Counts the frames that show a RESYNC snapshot.
    await evaluate(
      `window.__resync = 0; (function step() { if (window.__game.read().resync) window.__resync++; requestAnimationFrame(step); })()`,
    );
    const before = await read();
    expect(before.visibility).toBe('visible');

    const other = await attach('about:blank');
    await new Promise((r) => setTimeout(r, 500));
    const hidden = await read();
    expect(hidden.visibility).toBe('hidden');
    await new Promise((r) => setTimeout(r, 6000));
    const stillHidden = await read();
    expect(stillHidden.tick).toBe(hidden.tick);

    await send('Target.closeTarget', { targetId: other.targetId });
    await send('Target.activateTarget', { targetId: game.targetId });
    await new Promise((r) => setTimeout(r, 1000));
    const after = await read();
    const resyncFrames = await evaluate<number>('window.__resync');
    console.log(JSON.stringify({ before, hidden, stillHidden, after, resyncFrames }));
    expect(after.visibility).toBe('visible');
    // About one second of ticks at 30 Hz: the six hidden seconds are not replayed.
    expect(after.tick - stillHidden.tick).toBeGreaterThan(15);
    expect(after.tick - stillHidden.tick).toBeLessThan(45);
    expect(resyncFrames).toBeGreaterThan(0);
    expect(after.ticksDropped).toBe(before.ticksDropped);
    expect(after.torn).toBe(0);
  } finally {
    const gone = new Promise((r) => chrome.once('exit', r));
    chrome.kill();
    await gone;
    rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
  }
});

/** Where Chrome is installed; set CHROME_PATH where this is wrong. */
function systemChrome(): string {
  if (process.platform === 'darwin') return '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  if (process.platform === 'win32') return 'C:/Program Files/Google/Chrome/Application/chrome.exe';
  return '/usr/bin/google-chrome';
}
