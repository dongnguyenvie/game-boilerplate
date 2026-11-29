// Net state codes and the `NetStats` view (server spec §5.10.5). The field order mirrors
// `rb_sim_netcode::client::NetStats` (#[repr(C)], every field 4 bytes); hand-written until
// contract_gen emits it (decisions.md).

export const NetState = {
  Idle: 0,
  AwaitWelcome: 1,
  Loading: 2,
  Running: 3,
  Resyncing: 4,
  Closed: 5,
} as const;
export type NetState = (typeof NetState)[keyof typeof NetState];

/** u32 unless listed in `I32`/`F32`. */
export const NET_STATS_FIELDS = [
  'state',
  'close',
  'slot',
  'tickHz',
  'rttUs',
  'jitterUs',
  'leadUs',
  'leadTargetUs',
  'rate',
  'confirmedTick',
  'predictedTick',
  'rollbacks',
  'rollbackTicks',
  'maxDepth',
  'stalls',
  'resyncs',
  'snaps',
  'bytesIn',
  'bytesOut',
  'msgsIn',
  'msgsOut',
  'droppedOut',
  'ended',
  'winner',
  'inputDelay',
  'window',
] as const;
export type NetStatsField = (typeof NET_STATS_FIELDS)[number];
export type NetStats = Record<NetStatsField, number>;

const I32: ReadonlySet<NetStatsField> = new Set(['leadUs', 'leadTargetUs', 'winner']);
const F32: ReadonlySet<NetStatsField> = new Set(['rate']);

/** The stats block at `ptr`, for `readNetStats`. */
export function netStatsView(buf: ArrayBufferLike, ptr: number): DataView {
  return new DataView(buf, ptr, NET_STATS_FIELDS.length * 4);
}

/** Reads the stats block into `out`. */
export function readNetStats(v: DataView, out: NetStats): NetStats {
  for (let i = 0; i < NET_STATS_FIELDS.length; i++) {
    const f = NET_STATS_FIELDS[i] as NetStatsField;
    out[f] = F32.has(f) ? v.getFloat32(i * 4, true) : I32.has(f) ? v.getInt32(i * 4, true) : v.getUint32(i * 4, true);
  }
  return out;
}

export function emptyNetStats(): NetStats {
  const s = {} as NetStats;
  for (const f of NET_STATS_FIELDS) s[f] = 0;
  return s;
}

/** Posted to the page (worker → main, or directly in tier D) on state changes and at 4 Hz. */
export interface NetInfo {
  state: NetState;
  /** The WebSocket close code once closed (0 while open). */
  wsClose: number;
  stats: NetStats;
}

export type NetListener = (info: NetInfo) => void;

/** Agent debug (docs/debug.md): the client's side of its last desync. */
export interface DesyncDump {
  /** Desyncs this session saw. */
  count: number;
  tick: number;
  /** Hex, 16 digits. */
  clientHash: string;
  serverHash: string;
  /** `World::save_into` bytes after `tick`. */
  state: Uint8Array;
}

/** `desync`: the last dump (null: none); `nudge`: force one (true once a state is loaded). */
export type NetDebugOp = 'desync' | 'nudge';
export type NetDebugReply = DesyncDump | boolean | null;

/** What the page passes in `SimConfig.net` (structured-cloneable: it goes to the worker). */
export interface NetConfig {
  url: string;
  /** The raw ticket bytes (base64url-decoded `ticket` from the API). */
  ticket: Uint8Array;
  /** Caps `Welcome.max_predict` (the largest prediction window); 0 = 48. */
  maxPredict?: number;
}
