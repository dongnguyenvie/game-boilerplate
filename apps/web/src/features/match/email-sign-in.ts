// TEMPORARY email-only sign-in (`POST /v1/auth/email-bypass`, on only with AUTH_EMAIL_BYPASS=true on the API):
// no code, no mail. Remove with the API route before real users (docs/decisions.md).
import { detect } from '@repo/platform';

const EMAIL_KEY = 'game.email';
const TOKEN_KEY = 'game.apiToken';
const REFRESH_KEY = 'game.apiRefresh';
const DEVICE_KEY = 'game.deviceId';

interface SessionBody {
  session: { accessToken: string; refreshToken: string };
}

interface ProblemBody {
  code?: string;
  title?: string;
  detail?: string;
  errors?: { location?: string; message?: string }[];
}

/** An API failure as one readable line. */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

/** Reads a failed response into one line: the problem's detail (or field error), code and status. */
export async function apiError(res: Response, what: string): Promise<ApiError> {
  let p: ProblemBody | null = null;
  try {
    p = (await res.json()) as ProblemBody;
  } catch {
    // Not JSON (a proxy page): the status alone.
  }
  const field = p?.errors?.[0]?.message;
  const why = (field ?? p?.detail ?? p?.title ?? res.statusText) || 'request failed';
  if (res.status === 404 && what === 'Sign-in') {
    return new ApiError(404, 'Sign-in: email sign-in is not enabled on this server.');
  }
  if (res.status === 429) return new ApiError(429, `${what}: too many tries, wait a few minutes.`);
  return new ApiError(res.status, `${what}: ${why}${p?.code ? ` (${p.code})` : ''} [${res.status}]`);
}

/** Any thrown value as one line. */
export function errorLine(e: unknown): string {
  if (e instanceof ApiError) return e.message;
  if (e instanceof TypeError) return 'Cannot reach the server. Check your connection.';
  return e instanceof Error ? e.message : String(e);
}

/** A v4 uuid; `crypto.randomUUID` exists only in secure contexts (not a phone on http://<LAN IP>). */
function uuid(): string {
  if (typeof crypto.randomUUID === 'function') return crypto.randomUUID();
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = ((b[6] ?? 0) & 0x0f) | 0x40;
  b[8] = ((b[8] ?? 0) & 0x3f) | 0x80;
  const h = Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

/** The device id of this install, made once (sessions are per device). */
async function deviceId(): Promise<string> {
  const { storage } = detect();
  let id = await storage.get(DEVICE_KEY);
  if (!id) {
    id = uuid();
    await storage.set(DEVICE_KEY, id);
  }
  return id;
}

export const store = {
  email: async (): Promise<string> => (await detect().storage.get(EMAIL_KEY)) ?? '',
  token: async (): Promise<string> => (await detect().storage.get(TOKEN_KEY)) ?? '',
  /** The email the stored token belongs to (a `?token=` has none). */
  async setToken(token: string, email: string | null): Promise<void> {
    await detect().storage.set(TOKEN_KEY, token);
    if (email !== null) await detect().storage.set(EMAIL_KEY, email);
  },
  async clearToken(): Promise<void> {
    await detect().storage.remove(TOKEN_KEY);
    await detect().storage.remove(REFRESH_KEY);
  },
};

/** Basic shape check, like the API's: trimmed, lower case, `a@b`, at most 320 characters. */
export function normalizeEmail(raw: string): string | null {
  const e = raw.trim().toLowerCase();
  const at = e.indexOf('@');
  if (e.length > 320 || at < 1 || at === e.length - 1) return null;
  return e;
}

/** Signs in as `email` and stores the token pair; resolves to the access token. */
export async function signInWithEmail(apiBase: string, email: string): Promise<string> {
  const res = await fetch(`${apiBase}/auth/email-bypass`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ email, device: { deviceId: await deviceId(), platform: 'WEB' } }),
  });
  if (!res.ok) throw await apiError(res, 'Sign-in');
  const { session } = (await res.json()) as SessionBody;
  await store.setToken(session.accessToken, email);
  await detect().storage.set(REFRESH_KEY, session.refreshToken);
  return session.accessToken;
}
