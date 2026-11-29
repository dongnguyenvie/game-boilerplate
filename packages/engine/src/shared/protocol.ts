// Worker messages (§8.4), discriminated on `t`. M2 implements the tier-A subset; the tier-B messages
// are typed now so the worker and host switch on one union.
import type { NetConfig, NetDebugOp, NetDebugReply, NetInfo } from '../net/net-types';
import type { SabLayout } from './sab-layout';

export interface ContractInfo {
  version: number;
  lo: number;
  hi: number;
}

export type ToWorker =
  | {
      t: 'init';
      tier: 'A' | 'B';
      seed: number;
      tickHz: 30 | 60;
      decoCount: number;
      botMask: number;
      net?: NetConfig;
    }
  | { t: 'visibility'; hidden: boolean }
  /** Online: a new socket and ticket for the same `NetSim` (session resume). */
  | { t: 'net-reconnect'; url: string; ticket: Uint8Array }
  | { t: 'input'; words: Uint32Array; count: number; cam: Float32Array }
  | { t: 'return'; buf: ArrayBuffer }
  /** Agent debug (docs/debug.md); answered by a `net-debug` with the same `id`. */
  | { t: 'net-debug'; id: number; op: NetDebugOp }
  | { t: 'stop' };

export type FromWorker =
  | {
      t: 'ready';
      timeOrigin: number;
      sab: SharedArrayBuffer | null;
      layout: SabLayout;
      staticBuf: ArrayBuffer | null;
      contract: ContractInfo;
      slotBytes: number;
    }
  | { t: 'frame'; buf: ArrayBuffer; tick: number; eventCount: number }
  | { t: 'epoch'; epochMs: number; epochTick: number }
  | { t: 'net'; info: NetInfo }
  | { t: 'net-debug'; id: number; reply: NetDebugReply }
  | { t: 'fatal'; message: string; stack: string };
