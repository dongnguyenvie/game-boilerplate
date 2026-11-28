// Online flow (server spec §5.10.6): lobby → ticket → boot with `sim.net`. When the socket drops
// without a kick or reject, fetch a rejoin ticket and reconnect the same engine: `Hello` carries the
// confirmed tick, so the room resumes the session from its relay ring (or sends full state). The
// last try reboots the engine with a fresh session. When an open-room match ends (docs/specs/open-room.md), the page
// asks for an open room again after 3 s and boots a new engine.
import { NetState, type NetInfo, type NetListener, type SimConfig } from '@repo/engine';

import { MODE_HZ, MODES, showLobby, type LobbyResult } from './lobby';
import { ticketBytes, type MatchTicket } from './match-api';
import { NetOverlay } from './net-overlay';

const RECONNECT_TRIES = 4;
/** Delay before try n (1-based): 250 ms, 1 s, 2 s, 4 s. */
const RECONNECT_DELAY_MS = [250, 1000, 2000, 4000];
/** After an open room's match ends, the next one is asked for after this long. */
const OPEN_AGAIN_MS = 3000;

export interface OnlineBoot {
  sim: SimConfig;
  localPlayer: number;
  /** The match's uuid, from the ticket. */
  matchId: string;
  onNet: NetListener;
}

/** What `boot` returns: teardown and an in-place reconnect of the running session. */
export interface OnlineEngine {
  teardown(): void;
  netReconnect(url: string, ticket: Uint8Array): void;
}

type Boot = (o: OnlineBoot) => Promise<OnlineEngine>;

/**
 * A build with `VITE_API_URL` (a deploy) always calls that origin. `?api=` works only without it:
 * on a deployed page a crafted link would otherwise send the stored access token to another host.
 * The game WebSocket URL is not configured here: the match ticket carries it (`serverUrl`).
 */
function apiBase(q: URLSearchParams): string {
  const built = import.meta.env.VITE_API_URL?.replace(/\/+$/, '');
  if (built) return `${built}/v1`;
  return q.get('api') ?? `${location.protocol}//${location.hostname}:7001/v1`;
}

function bootOf(lobby: LobbyResult, ticket: MatchTicket, onNet: NetListener): OnlineBoot {
  return {
    sim: {
      seed: 0,
      tickHz: MODE_HZ[lobby.mode] ?? 60,
      decoCount: 0,
      botMask: 0,
      net: { url: ticket.serverUrl, ticket: ticketBytes(ticket.ticket) },
    },
    localPlayer: ticket.slot,
    matchId: ticket.matchId,
    onNet,
  };
}

/** A close we should come back from: the socket dropped, no Reject/Kick (`stats.close` 0 or 1). */
function recoverable(info: NetInfo): boolean {
  return info.state === NetState.Closed && info.wsClose !== 1000 && info.stats.close < 100 && !info.stats.ended;
}

export async function onlineBoot(hudRoot: HTMLElement, search: string, boot: Boot): Promise<void> {
  const q = new URLSearchParams(search);
  const lobby = await showLobby(document.body, apiBase(q), search);
  const overlay = new NetOverlay(document.body);
  let engine: OnlineEngine | null = null;
  let tries = 0;
  let reconnecting = false;
  let restarting = false;

  /** A new open room ticket and a fresh engine (the match ended). */
  const openAgain = async (): Promise<void> => {
    const r = await lobby.api.request(MODES.open, lobby.region);
    if (!r.match) throw new Error(`open room request ${r.status}`);
    lobby.ticket = r.match;
    tries = 0;
    engine?.teardown();
    engine = null;
    hudRoot.replaceChildren();
    overlay.setBanner(null);
    engine = await boot(bootOf(lobby, r.match, onNet));
  };

  const reconnect = async (): Promise<void> => {
    const t = await lobby.api.rejoin(lobby.ticket.matchId);
    if (tries < RECONNECT_TRIES && engine) {
      engine.netReconnect(t.serverUrl, ticketBytes(t.ticket));
      return;
    }
    // Last try: a fresh engine and session (full state from the room).
    engine?.teardown();
    engine = null;
    hudRoot.replaceChildren();
    engine = await boot(bootOf(lobby, t, onNet));
  };

  const onNet: NetListener = (info) => {
    overlay.update(info);
    if (info.state === NetState.Running && tries > 0) {
      tries = 0;
      overlay.setBanner(null);
    }
    if (lobby.mode === MODES.open && info.stats.ended && info.state === NetState.Closed) {
      if (restarting) return;
      restarting = true;
      overlay.setBanner('match over: next open room…');
      setTimeout(() => {
        openAgain()
          .catch((e: unknown) => {
            console.warn('open room failed', e);
            overlay.setBanner('disconnected');
          })
          .finally(() => {
            restarting = false;
          });
      }, OPEN_AGAIN_MS);
      return;
    }
    if (reconnecting || !recoverable(info)) {
      if (info.state === NetState.Closed && !recoverable(info)) overlay.setBanner('disconnected');
      return;
    }
    if (tries >= RECONNECT_TRIES) {
      overlay.setBanner('connection lost');
      return;
    }
    reconnecting = true;
    tries += 1;
    overlay.setBanner(`reconnecting (${tries}/${RECONNECT_TRIES})…`);
    setTimeout(
      () => {
        reconnect()
          .catch((e: unknown) => console.warn('rejoin failed', e))
          .finally(() => {
            reconnecting = false;
          });
      },
      RECONNECT_DELAY_MS[tries - 1] ?? 1000,
    );
  };

  engine = await boot(bootOf(lobby, lobby.ticket, onNet));
}
