// One tier-B frame buffer (§8.4): the slot image, a small telemetry block, then the events of every
// tick since the previous frame. Tier B has no shared control block, so the telemetry rides along.
import { Event } from '@repo/contract';

import { EVENT_RING_CAP } from './sab-layout';

/** Buffers the worker allocates once; main holds at most 4 (2 in use + newest + 1 spare). */
export const POOL_SIZE = 6;
/** Frames main keeps before returning the oldest. */
export const POOL_HOLD_MAX = 4;
/** Commands main batches into one `input` message. */
export const INPUT_BATCH_CAP = 64;

/** Int32 word indices of the telemetry block. */
export const POOL_TEL = {
  TICK_US_AVG: 0,
  TICK_US_MAX: 1,
  TICKS_DROPPED: 2,
  SNAPS_SKIPPED: 3,
  EVENTS_LOST: 4,
} as const;
const TEL_BYTES = 32;

export interface PoolLayout {
  readonly slotBytes: number;
  readonly telOffset: number;
  readonly eventOffset: number;
  readonly eventCap: number;
  readonly totalBytes: number;
}

export function computePoolLayout(slotBytes: number): PoolLayout {
  const telOffset = Math.ceil(slotBytes / 8) * 8;
  const eventOffset = telOffset + TEL_BYTES;
  return {
    slotBytes,
    telOffset,
    eventOffset,
    eventCap: EVENT_RING_CAP,
    totalBytes: eventOffset + EVENT_RING_CAP * Event.WORDS * 4,
  };
}
