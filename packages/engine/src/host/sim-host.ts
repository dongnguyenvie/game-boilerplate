// What the engine needs from a sim host, whatever the tier (A/B worker, D inline).
import type { FrameView, StaticView } from '@repo/contract';

import type { FrameSource } from '../frame/frame-source';
import type { CommandSink } from '../input/input-sampler';
import type { NetDebugOp, NetDebugReply } from '../net/net-types';
import type { ContractInfo } from '../shared/protocol';

export interface InputSink extends CommandSink {
  readonly dropped: number;
}

export interface SimHost {
  readonly source: FrameSource;
  readonly input: InputSink;
  readonly contract: ContractInfo;
  /** Telemetry words at `CTRL` indices: the SAB/ArrayBuffer control block (A/D) or a mirror (B). */
  readonly ctrl: Int32Array;
  /** Views to assert the contract on before the first frame; [0] seeds the frame pair. */
  readonly views: readonly FrameView[];
  staticOf(version: number): StaticView;
  setCullRect(cx: number, cy: number, halfW: number, halfH: number): void;
  setHidden(hidden: boolean): void;
  /** Before `acquire` (tier D runs the due ticks here). */
  beforeFrame(nowMs: number): void;
  /** After `onFrame` (tier B posts this frame's commands and cull rect). */
  afterFrame(): void;
  stepTicks?(n: number): void;
  /** Online: a new socket and ticket for the running session. */
  netReconnect(url: string, ticket: Uint8Array): void;
  /** Agent debug (docs/debug.md): the sim's desync dump, or a forced desync. */
  netDebug(op: NetDebugOp): Promise<NetDebugReply>;
  dispose(): void;
}
