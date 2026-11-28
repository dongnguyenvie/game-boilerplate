// The matchmaking endpoints of bins/api (server spec §6): request, poll, cancel, rejoin.
import { apiError } from './email-sign-in';

export interface MatchTicket {
  matchId: string;
  serverUrl: string;
  slot: number;
  /** Base64url, no padding. */
  ticket: string;
  ticketExpiresAt: string;
}

export interface RequestCreated {
  requestId: string;
  /** `queued`, or `matched` with the ticket at once (the `open` mode). */
  status: string;
  match?: MatchTicket;
}

interface RequestPoll {
  status: 'queued' | 'matched' | 'cancelled' | 'expired';
  match?: MatchTicket;
}

export class MatchApi {
  /** `renew` gets a fresh access token after a 401 (the access token lives 15 min); the call is retried once. */
  constructor(
    private readonly base: string,
    private token: string,
    private readonly renew?: () => Promise<string>,
  ) {}

  private send(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<Response> {
    return fetch(`${this.base}${path}`, {
      method,
      signal,
      headers: {
        Authorization: `Bearer ${this.token}`,
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  }

  private async call<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T | null> {
    let res = await this.send(method, path, body, signal);
    if (res.status === 401 && this.renew) {
      this.token = await this.renew();
      res = await this.send(method, path, body, signal);
    }
    if (!res.ok) throw await apiError(res, 'Matchmaking');
    return res.status === 204 ? null : ((await res.json()) as T);
  }

  async request(mode: string, region?: string): Promise<RequestCreated> {
    const r = await this.call<RequestCreated>('POST', '/matchmaking/requests', region ? { mode, region } : { mode });
    return r as RequestCreated;
  }

  /**
   * The request's status. With `waitMs` the API holds a `queued` one (long poll) and answers as soon as the match
   * forms, or after the wait (it caps it at 5 s). An API without long polling answers at once.
   */
  poll(id: string, waitMs: number, signal?: AbortSignal): Promise<RequestPoll | null> {
    return this.call<RequestPoll>('GET', `/matchmaking/requests/${id}?waitMs=${waitMs}`, undefined, signal);
  }

  async cancel(id: string): Promise<void> {
    await this.call('DELETE', `/matchmaking/requests/${id}`);
  }

  async rejoin(matchId: string): Promise<MatchTicket> {
    return (await this.call<MatchTicket>('POST', `/matchmaking/matches/${matchId}/ticket`)) as MatchTicket;
  }
}

/** Base64url (no padding) → bytes. */
export function ticketBytes(b64url: string): Uint8Array {
  const b64 = b64url.replace(/-/g, '+').replace(/_/g, '/');
  const bin = atob(b64 + '='.repeat((4 - (b64.length % 4)) % 4));
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}
