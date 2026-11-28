// The online lobby (?online): an email field (TEMPORARY sign-in without a code, see email-sign-in.ts), Quick match
// (`?mode=` picks its mode), Open room (docs/specs/open-room.md: the ticket comes with the request, no poll) and, in a
// dev build only, Dev duel (the production API refuses `duel-dev`). Long-polls a queued request until a ticket arrives
// (server spec §5.10.6). `?token=<access token>` still skips the sign-in.
import { errorLine, normalizeEmail, signInWithEmail, store } from './email-sign-in';
import { MatchApi, type MatchTicket } from './match-api';

/** How long the API may hold one status request. */
const POLL_WAIT_MS = 5000;
/** The least time between the starts of two status requests that bring no ticket (an API that does not hold them). */
const POLL_GAP_MS = 500;

export const MODES = { quick: 'arena8', open: 'open', duel: 'duel-dev' } as const;
/** Tick rate per mode (rb_sim_netcode::online_world). */
export const MODE_HZ: Record<string, 30 | 60> = { arena8: 60, 'duel-dev': 60, 'arena8-sync': 30, open: 60 };

export interface LobbyResult {
  api: MatchApi;
  mode: string;
  region?: string;
  ticket: MatchTicket;
}

/** Shows the lobby; resolves once a match ticket is in hand. */
export async function showLobby(root: HTMLElement, apiBase: string, search: string): Promise<LobbyResult> {
  const q = new URLSearchParams(search);
  const box = document.createElement('div');
  box.id = 'lobby';
  box.style.cssText =
    'position:fixed;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center;' +
    'gap:10px;padding:16px;box-sizing:border-box;overflow:auto;text-align:center;overflow-wrap:anywhere;' +
    'background:rgba(10,12,16,0.85);color:#f2f4f8;font:14px/1.4 system-ui,sans-serif;z-index:5';
  const urlToken = q.get('token');
  if (urlToken) await store.setToken(urlToken, null);
  // Read before the form exists, so a late value never overwrites what the player types.
  const storedEmail = await store.email();
  const email = document.createElement('input');
  email.type = 'email';
  email.name = 'email';
  email.autocomplete = 'email';
  email.inputMode = 'email';
  email.autocapitalize = 'none';
  email.spellcheck = false;
  email.placeholder = 'you@example.com';
  email.setAttribute('aria-label', 'Email');
  email.value = storedEmail;
  // 16px text: iOS Safari zooms into a focused field with smaller text.
  email.style.cssText =
    'width:320px;max-width:100%;box-sizing:border-box;padding:8px;min-height:44px;font:inherit;font-size:16px;' +
    'flex-shrink:0';
  const note = document.createElement('div');
  note.textContent = urlToken ? 'Signed in with the link token.' : 'Type an email and play. No password, no code.';
  note.style.cssText = 'opacity:0.7;font-size:13px;max-width:320px';
  const quick = button('Quick match');
  quick.type = 'submit';
  const open = button('Open room');
  open.type = 'button';
  // Dev only: the production API answers `duel-dev` with UNKNOWN_MODE.
  const duel = import.meta.env.DEV ? button('Dev duel') : null;
  if (duel) duel.type = 'button';
  const cancel = button('Cancel');
  cancel.type = 'button';
  cancel.hidden = true;
  const status = document.createElement('div');
  status.setAttribute('role', 'status');
  status.style.cssText = 'max-width:320px;min-height:1.4em';
  // A form, so Enter (or the phone keyboard's Go) is Quick match.
  const form = document.createElement('form');
  form.noValidate = true;
  form.style.cssText = 'display:contents';
  form.append(email, note, quick, open, ...(duel ? [duel] : []), cancel, status);
  box.append(form);
  root.append(box);

  return new Promise<LobbyResult>((resolve) => {
    let requestId: string | null = null;
    let api: MatchApi | null = null;
    /** Ends the held status request and its loop. */
    let polling: AbortController | null = null;
    const region = q.get('region') ?? undefined;
    const enable = (on: boolean): void => {
      for (const b of [quick, open, duel]) if (b) b.disabled = !on;
    };
    const idle = (msg: string): void => {
      polling?.abort();
      polling = null;
      requestId = null;
      enable(true);
      cancel.hidden = true;
      status.textContent = msg;
    };
    const poll = async (mode: string, a: MatchApi, id: string, signal: AbortSignal): Promise<void> => {
      while (!signal.aborted) {
        const sent = performance.now();
        const r = await a.poll(id, POLL_WAIT_MS, signal);
        if (signal.aborted) return;
        if (r?.status === 'matched' && r.match) {
          box.remove();
          resolve({ api: a, mode, region, ticket: r.match });
          return;
        }
        if (r?.status !== 'queued' && r?.status !== 'matched') {
          idle(`Request ${r?.status ?? 'gone'}.`);
          return;
        }
        const gap = POLL_GAP_MS - (performance.now() - sent);
        if (gap > 0) await new Promise((next) => setTimeout(next, gap));
      }
    };
    /** The access token: the stored one when it is this email's (or a `?token=` one), else a fresh sign-in. */
    const signIn = async (): Promise<MatchApi> => {
      const addr = normalizeEmail(email.value);
      if (urlToken && !email.value.trim()) return new MatchApi(apiBase, urlToken);
      if (!addr) throw new Error('Enter a valid email, like you@example.com.');
      email.value = addr;
      const renew = (): Promise<string> => signInWithEmail(apiBase, addr);
      const stored = await store.token();
      if (stored && (await store.email()) === addr) return new MatchApi(apiBase, stored, renew);
      await store.clearToken();
      status.textContent = 'Signing in…';
      return new MatchApi(apiBase, await renew(), renew);
    };
    const go = (mode: string): void => {
      enable(false);
      status.textContent = '';
      signIn()
        .then((a) => {
          api = a;
          status.textContent = mode === MODES.open ? 'Joining the open room…' : `Searching (${mode})…`;
          return a.request(mode, region);
        })
        .then((r) => {
          if (r.status === 'matched' && r.match) {
            box.remove();
            resolve({ api: api as MatchApi, mode, region, ticket: r.match });
            return;
          }
          requestId = r.requestId;
          cancel.hidden = false;
          const controller = (polling = new AbortController());
          // A cancel aborts the held request: its rejection is not an error to show.
          return poll(mode, api as MatchApi, r.requestId, controller.signal).catch((e: unknown) => {
            if (!controller.signal.aborted) idle(errorLine(e));
          });
        })
        .catch((e: unknown) => idle(errorLine(e)));
    };
    // `?mode=arena8-sync` points Quick match at another public mode (the 30 Hz state-sync arena).
    const quickMode = q.get('mode') ?? MODES.quick;
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      if (!quick.disabled) go(quickMode in MODE_HZ ? quickMode : MODES.quick);
    });
    open.addEventListener('click', () => go(MODES.open));
    duel?.addEventListener('click', () => go(MODES.duel));
    cancel.addEventListener('click', () => {
      const id = requestId;
      if (api && id) api.cancel(id).catch(() => {});
      idle('Cancelled.');
    });
  });
}

function button(label: string): HTMLButtonElement {
  const b = document.createElement('button');
  b.textContent = label;
  // One column, full width up to 320 px: fits a phone, 44 px touch targets.
  b.style.cssText =
    'width:320px;max-width:100%;box-sizing:border-box;min-height:44px;flex-shrink:0;padding:8px 18px;font:inherit;' +
    'cursor:pointer';
  return b;
}
