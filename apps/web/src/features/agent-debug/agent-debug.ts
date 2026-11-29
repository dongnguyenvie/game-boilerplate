// `window.__agent`: a JSON debug API for coding agents (docs/debug.md). Only a dev build or a build with
// VITE_AGENT_DEBUG=1 contains this module: start.ts imports it behind `AGENT_DEBUG`, so production bundles do
// not. Nothing here runs per frame; reads happen when an agent calls in.
import { C, Pose, PlayerStats, StatsHead } from '@repo/contract';
import {
  Action,
  AimSource,
  NetState,
  type Engine,
  type EngineFatal,
  type FrameContext,
  type NetInfo,
  type RenderStats,
} from '@repo/engine';

/** Bumped on a breaking change to any shape below. */
export const AGENT_API_VERSION = 1;
const LOG_CAP = 1000;
const MSG_CAP = 2000;

export type LogLevel = 'error' | 'warn' | 'info' | 'log';

export interface LogEntry {
  /** Increasing from 1; `logs(since)` returns the entries after it. */
  seq: number;
  /** ms since page load. */
  t: number;
  level: LogLevel;
  /** `console`, `window` (uncaught), `promise` (unhandled rejection), `engine` (fatal), `net` (state change). */
  src: 'console' | 'window' | 'promise' | 'engine' | 'net';
  msg: string;
}

export interface PlayerState {
  slot: number;
  x: number;
  y: number;
  rot: number;
  hp: number;
  kills: number;
  deaths: number;
  alive: boolean;
  respawnTicks: number;
}

export interface AgentState {
  version: number;
  /** False until the engine is up and a frame was drawn. */
  running: boolean;
  tier: string | null;
  backend: string;
  me: number;
  /** Online: the match uuid; the game server logs it as 32 hex digits (no dashes). */
  matchId: string | null;
  tick: number;
  resync: boolean;
  visible: number;
  total: number;
  fatal: EngineFatal | null;
  net: { state: string; wsClose: number } | null;
  players: PlayerState[];
  perf: FrameContext['perf'] | null;
}

export interface InputRequest {
  /** Analog move, sim axes (y up), clamped to length 1. */
  move?: [number, number];
  /** Aim direction, sim axes. */
  aim?: [number, number];
  fire?: boolean;
  /** Hold for this long, then release move and fire (default 500). */
  ms?: number;
}

/** The client's side of its last desync (docs/debug.md); the game server keeps the other side. */
export interface DesyncReport {
  matchId: string | null;
  me: number;
  /** Desyncs this session saw. */
  count: number;
  tick: number;
  clientHash: string;
  serverHash: string;
  /** The client's `World::save_into` bytes after `tick`, base64. */
  state: string;
}

/** What boot hands over once the engine exists; read lazily. */
export interface EngineLink {
  engine: Engine;
  me: number;
  matchId: string | null;
  stats: RenderStats;
  ctx(): FrameContext | null;
}

const NET_NAMES = Object.fromEntries(Object.entries(NetState).map(([k, v]) => [v, k])) as Record<number, string>;

const logs: LogEntry[] = [];
let seq = 0;
let link: EngineLink | null = null;
let fatal: EngineFatal | null = null;
let lastNet: NetInfo | null = null;
let releaseTimer: ReturnType<typeof setTimeout> | null = null;
let installed = false;

function text(v: unknown): string {
  if (v instanceof Error) return v.stack ?? `${v.name}: ${v.message}`;
  if (typeof v === 'string') return v;
  try {
    return JSON.stringify(v) ?? String(v);
  } catch {
    return String(v);
  }
}

function push(level: LogLevel, src: LogEntry['src'], msg: string): void {
  seq += 1;
  logs.push({
    seq,
    t: Math.round(performance.now()),
    level,
    src,
    msg: msg.length > MSG_CAP ? `${msg.slice(0, MSG_CAP)}…` : msg,
  });
  if (logs.length > LOG_CAP) logs.splice(0, logs.length - LOG_CAP);
}

function player(c: FrameContext, p: number): PlayerState {
  const { curr } = c.pair;
  const at = p * Pose.WORDS;
  return {
    slot: p,
    x: curr.pose[at + Pose.X] ?? 0,
    y: curr.pose[at + Pose.Y] ?? 0,
    rot: curr.pose[at + Pose.ROT] ?? 0,
    hp: curr.player(p, PlayerStats.HP),
    kills: curr.player(p, PlayerStats.KILLS),
    deaths: curr.player(p, PlayerStats.DEATHS),
    alive: (curr.player(p, PlayerStats.FLAGS) & C.PLAYER_ALIVE) !== 0,
    respawnTicks: curr.player(p, PlayerStats.RESPAWN_TICKS),
  };
}

function state(): AgentState {
  const c = link?.ctx() ?? null;
  const players: PlayerState[] = [];
  if (c) for (let p = 0; p < C.MAX_PLAYERS; p++) players.push(player(c, p));
  return {
    version: AGENT_API_VERSION,
    running: c !== null && fatal === null,
    tier: link?.engine.tier ?? null,
    backend: link?.stats.backend ?? '',
    me: link?.me ?? 0,
    matchId: link?.matchId ?? null,
    tick: c?.pair.curr.tick ?? 0,
    resync: c?.pair.resync ?? false,
    visible: c?.pair.curr.visibleCount ?? 0,
    total: c ? c.pair.curr.statsHeadWord(StatsHead.ENTITY_TOTAL) : 0,
    fatal,
    net: lastNet ? { state: NET_NAMES[lastNet.state] ?? String(lastNet.state), wsClose: lastNet.wsClose } : null,
    players,
    perf: c ? { ...c.perf } : null,
  };
}

function base64(b: Uint8Array): string {
  let s = '';
  for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
  return btoa(s);
}

/** Online: the last desync this client saw, or null. */
async function desync(): Promise<DesyncReport | null> {
  if (!link) return null;
  const r = await link.engine.netDebug('desync');
  if (r === null || typeof r !== 'object') return null;
  return {
    matchId: link.matchId,
    me: link.me,
    count: r.count,
    tick: r.tick,
    clientHash: r.clientHash,
    serverHash: r.serverHash,
    state: base64(r.state),
  };
}

function release(): void {
  const s = link?.engine.input.state;
  if (!s) return;
  s.moveX = 0;
  s.moveY = 0;
  s.release(Action.Fire);
}

/** Drives the local player like a touch stick would; resolves after the hold. */
function input(req: InputRequest): Promise<void> {
  const s = link?.engine.input.state;
  if (!s) return Promise.reject(new Error('engine not started'));
  if (releaseTimer) clearTimeout(releaseTimer);
  const [mx, my] = req.move ?? [0, 0];
  const len = Math.hypot(mx, my);
  const k = len > 1 ? 1 / len : 1;
  s.moveX = mx * k;
  s.moveY = my * k;
  if (req.aim) {
    const al = Math.hypot(req.aim[0], req.aim[1]);
    s.aimSource = AimSource.Direction;
    s.aimX = al > 0 ? req.aim[0] / al : 0;
    s.aimY = al > 0 ? req.aim[1] / al : 0;
  }
  if (req.fire) s.press(Action.Fire);
  else s.release(Action.Fire);
  const ms = req.ms ?? 500;
  return new Promise((resolve) => {
    releaseTimer = setTimeout(() => {
      releaseTimer = null;
      release();
      resolve();
    }, ms);
  });
}

/** Resolves once a frame has been drawn (or rejects on a fatal / after `timeoutMs`). */
function ready(timeoutMs = 20_000): Promise<AgentState> {
  const t0 = performance.now();
  return new Promise((resolve, reject) => {
    const poll = (): void => {
      const s = state();
      if (s.running) resolve(s);
      else if (fatal) reject(new Error(`fatal ${fatal.kind}: ${fatal.message}`));
      else if (performance.now() - t0 > timeoutMs) reject(new Error('no frame yet'));
      else setTimeout(poll, 50);
    };
    poll();
  });
}

/** Captures the console, uncaught errors and rejections from now on, and exposes `window.__agent`. */
export function install(): void {
  if (installed) return;
  installed = true;
  for (const level of ['error', 'warn', 'info', 'log'] as const) {
    const orig = console[level].bind(console);
    console[level] = (...args: unknown[]): void => {
      push(level, 'console', args.map(text).join(' '));
      orig(...args);
    };
  }
  addEventListener('error', (e) =>
    push('error', 'window', e.error ? text(e.error) : `${e.message} (${e.filename}:${e.lineno})`),
  );
  addEventListener('unhandledrejection', (e) => push('error', 'promise', text(e.reason)));
  const api = {
    version: AGENT_API_VERSION,
    state,
    logs: (since = 0): LogEntry[] => logs.filter((l) => l.seq > since),
    net: (): NetInfo | null => (lastNet ? { ...lastNet, stats: { ...lastNet.stats } } : null),
    input,
    /** Tier D only (`?tier=D`): advances exactly `n` ticks. */
    step: (n: number): boolean => {
      if (!link?.engine.stepTicks) return false;
      link.engine.stepTicks(n);
      return true;
    },
    ready,
    desync,
    /** Online: makes this client's state differ from the room's, so the next hash check reports a desync. */
    desyncNow: async (): Promise<boolean> => (await link?.engine.netDebug('nudge')) === true,
  };
  Object.assign(window, { __agent: api });
  push('info', 'console', `agent debug v${AGENT_API_VERSION} on ${location.href}`);
}

/** Called by boot once the engine exists (again after an online reboot). */
export function attach(l: EngineLink): void {
  link = l;
  fatal = null;
}

export function onFatal(err: EngineFatal): void {
  fatal = err;
  push('error', 'engine', `${err.kind}: ${err.message}${err.stack ? `\n${err.stack}` : ''}`);
}

/** Every NetInfo (4 Hz); a state change also goes to the log. */
export function onNet(info: NetInfo): void {
  if (!lastNet || lastNet.state !== info.state) {
    const close = info.wsClose ? ` (close ${info.wsClose})` : '';
    push(info.state === NetState.Closed ? 'warn' : 'info', 'net', `net ${NET_NAMES[info.state] ?? info.state}${close}`);
  }
  lastNet = info;
}
