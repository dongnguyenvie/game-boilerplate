// SAB regions and control words (docs/specs/client.md §8.2). Pure: the worker allocates with it, main
// reads the numbers from `ready`.
import { Command, Event } from '@repo/contract';

export const CONTROL_BYTES = 256;
export const INPUT_CAP = 256;
export const EVENT_RING_CAP = 1024;
export const SLOT_COUNT = 4;
const ALIGN = 64;

/** Control word indices (Int32 words of the control region). */
export const CTRL = {
  LATEST: 0,
  HELD: 1,
  WRITING: 2,
  STATIC_VERSION: 3,
  WORKER_FLAGS: 4,
  EPOCH_SEQ: 5,
  /** Float64 index of `EPOCH_MS` (byte 32 = words 8–9). */
  EPOCH_MS_F64: 4,
  EPOCH_TICK: 10,
  TICK_HZ: 11,
  TICK_US_AVG: 12,
  TICK_US_MAX: 13,
  TICKS_DROPPED: 14,
  SNAPS_SKIPPED: 15,
  CAM_X: 16,
  CAM_Y: 17,
  HALF_W: 18,
  HALF_H: 19,
  CAM_SEQ: 20,
  IN_HEAD: 24,
  IN_TAIL: 25,
  IN_CAP: 26,
  EV_WRITE: 28,
  EV_CAP: 29,
} as const;

export const WorkerFlag = { Running: 1, Paused: 2, Fatal: 4 } as const;

export interface SabLayout {
  readonly totalBytes: number;
  readonly staticOffset: number;
  readonly staticBytes: number;
  readonly inputOffset: number;
  readonly inputCap: number;
  readonly eventOffset: number;
  readonly eventCap: number;
  readonly slotOffsets: readonly number[];
  readonly slotBytes: number;
}

function align(n: number): number {
  return Math.ceil(n / ALIGN) * ALIGN;
}

export function computeSabLayout(slotBytes: number, staticBytes: number): SabLayout {
  const staticOffset = CONTROL_BYTES;
  const inputOffset = staticOffset + align(staticBytes);
  const eventOffset = inputOffset + align(INPUT_CAP * Command.WORDS * 4);
  let at = eventOffset + align(EVENT_RING_CAP * Event.WORDS * 4);
  const slotOffsets: number[] = [];
  for (let s = 0; s < SLOT_COUNT; s++) {
    slotOffsets.push(at);
    at = align(at + slotBytes);
  }
  return {
    totalBytes: at,
    staticOffset,
    staticBytes,
    inputOffset,
    inputCap: INPUT_CAP,
    eventOffset,
    eventCap: EVENT_RING_CAP,
    slotOffsets,
    slotBytes,
  };
}

/** Sets the control words a fresh buffer needs (worker, before `ready`). */
export function initControl(ctrl: Int32Array, layout: SabLayout, tickHz: number): void {
  ctrl.fill(0, 0, CONTROL_BYTES >>> 2);
  Atomics.store(ctrl, CTRL.LATEST, -1);
  Atomics.store(ctrl, CTRL.WRITING, -1);
  Atomics.store(ctrl, CTRL.TICK_HZ, tickHz);
  Atomics.store(ctrl, CTRL.IN_CAP, layout.inputCap);
  Atomics.store(ctrl, CTRL.EV_CAP, layout.eventCap);
}

export function controlView(sab: ArrayBufferLike): Int32Array {
  return new Int32Array(sab, 0, CONTROL_BYTES >>> 2);
}

/** Main → host cull rect (tier A/D). A torn float read only mis-culls one tick; the margin covers it. */
export function writeCullRect(
  ctrl: Int32Array,
  ctrlF32: Float32Array,
  cx: number,
  cy: number,
  halfW: number,
  halfH: number,
): void {
  ctrlF32[CTRL.CAM_X] = cx;
  ctrlF32[CTRL.CAM_Y] = cy;
  ctrlF32[CTRL.HALF_W] = halfW;
  ctrlF32[CTRL.HALF_H] = halfH;
  Atomics.add(ctrl, CTRL.CAM_SEQ, 1);
}
