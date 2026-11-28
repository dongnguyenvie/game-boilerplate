import { C, type EventCursor, type FrameView } from '@repo/contract';

export interface FramePair {
  prev: FrameView;
  curr: FrameView;
  alpha: number;
  resync: boolean;
}

export interface SourceCounters {
  torn: number;
  stale: number;
  lost: number;
  dropped: number;
}

export interface FrameSource {
  /** Fills `out` for this frame. false = nothing to draw yet. Never allocates. */
  acquire(nowMs: number, out: FramePair): boolean;
  readonly events: EventCursor;
  readonly counters: SourceCounters;
  dispose(): void;
}

/** Slot indices chosen by `selectPair`; -1 = none. */
export interface PairIndex {
  prev: number;
  curr: number;
  alpha: number;
}

/**
 * Picks the slots to interpolate between (§8.5). `valid` is a bitmask over `ticks`. `curr` is the
 * slot with the smallest tick > renderTick, `prev` the one with the largest tick ≤ renderTick.
 * renderTick = +Infinity (no epoch yet) picks the newest, alpha 1.
 */
export function selectPair(ticks: ArrayLike<number>, valid: number, renderTick: number, out: PairIndex): void {
  let prev = -1;
  let curr = -1;
  let newest = -1;
  for (let s = 0; s < ticks.length; s++) {
    if ((valid & (1 << s)) === 0) continue;
    const t = ticks[s] as number;
    if (newest < 0 || t > (ticks[newest] as number)) newest = s;
    if (t > renderTick) {
      if (curr < 0 || t < (ticks[curr] as number)) curr = s;
    } else if (prev < 0 || t > (ticks[prev] as number)) {
      prev = s;
    }
  }
  if (curr < 0) {
    out.prev = out.curr = newest;
    out.alpha = 1;
    return;
  }
  if (prev < 0) {
    out.prev = out.curr = curr;
    out.alpha = 1;
    return;
  }
  const tp = ticks[prev] as number;
  const tc = ticks[curr] as number;
  const a = (renderTick - tp) / (tc - tp);
  out.prev = prev;
  out.curr = curr;
  out.alpha = a < 0 ? 0 : a > 1 ? 1 : a;
}

/** A frame flagged RESYNC snaps: no interpolation into it. Returns `out.resync`. */
export function applyResync(out: FramePair): boolean {
  out.resync = (out.curr.flags & C.HEADER_RESYNC) !== 0;
  if (out.resync) {
    out.prev = out.curr;
    out.alpha = 1;
  }
  return out.resync;
}
