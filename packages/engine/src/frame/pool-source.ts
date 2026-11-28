// Tier B frame source (§8.5): frames arrive as transferred buffers; up to 4 are kept, pairs are picked
// by the same `selectPair` rule, and every buffer older than `prev` goes back to the worker.
import { Event, FrameView, type EventCursor } from '@repo/contract';

import type { SimClock } from '../clock/sim-clock';
import { POOL_HOLD_MAX, POOL_SIZE, POOL_TEL, type PoolLayout } from '../shared/pool-layout';
import { CTRL } from '../shared/sab-layout';
import {
  applyResync,
  selectPair,
  type FramePair,
  type FrameSource,
  type PairIndex,
  type SourceCounters,
} from './frame-source';

const W = Event.WORDS;

/** Main-side event queue fed from each frame's events (cap 1024, drops the oldest when full). */
class FrameEventQueue implements EventCursor {
  private readonly ring: Uint32Array;
  private readonly cap: number;
  private read = 0;
  private write = 0;
  lost = 0;

  constructor(cap: number) {
    this.cap = cap;
    this.ring = new Uint32Array(cap * W);
  }

  push(src: Uint32Array, at: number, count: number): void {
    const mask = this.cap - 1;
    for (let e = 0; e < count; e++) {
      if ((this.write - this.read) >>> 0 >= this.cap) {
        this.read = (this.read + 1) >>> 0;
        this.lost++;
      }
      const o = (this.write & mask) * W;
      const s = at + e * W;
      for (let i = 0; i < W; i++) this.ring[o + i] = src[s + i] as number;
      this.write = (this.write + 1) >>> 0;
    }
  }

  next(out: Uint32Array): boolean {
    if (this.read === this.write) return false;
    const o = (this.read & (this.cap - 1)) * W;
    for (let i = 0; i < W; i++) out[i] = this.ring[o + i] as number;
    this.read = (this.read + 1) >>> 0;
    return true;
  }
}

export class PoolSource implements FrameSource {
  readonly counters: SourceCounters = { torn: 0, stale: 0, lost: 0, dropped: 0 };
  private readonly queue: FrameEventQueue;
  private readonly layout: PoolLayout;
  private readonly clock: SimClock;
  private readonly tel: Int32Array;
  private readonly giveBack: (buf: ArrayBuffer) => void;
  private readonly bufs: (ArrayBuffer | null)[] = [];
  private readonly views: (FrameView | null)[] = [];
  private readonly ticks = new Float64Array(POOL_SIZE);
  private readonly idx: PairIndex = { prev: -1, curr: -1, alpha: 1 };
  private valid = 0;
  private held = 0;
  private workerEventsLost = 0;
  /** Entries of the last acquired pair; never returned while in use. */
  private usePrev = -1;
  private useCurr = -1;

  /** `tel` mirrors the worker telemetry at CTRL indices (tier B has no shared control block). */
  constructor(layout: PoolLayout, clock: SimClock, tel: Int32Array, giveBack: (buf: ArrayBuffer) => void) {
    this.layout = layout;
    this.clock = clock;
    this.tel = tel;
    this.giveBack = giveBack;
    this.queue = new FrameEventQueue(layout.eventCap);
    for (let i = 0; i < POOL_SIZE; i++) {
      this.bufs.push(null);
      this.views.push(null);
    }
  }

  get events(): EventCursor {
    return this.queue;
  }

  /** Newest frame, or null before the first one. */
  newest(): FrameView | null {
    let best = -1;
    for (let s = 0; s < POOL_SIZE; s++) {
      if ((this.valid & (1 << s)) !== 0 && (best < 0 || (this.ticks[s] as number) > (this.ticks[best] as number))) {
        best = s;
      }
    }
    return best < 0 ? null : (this.views[best] as FrameView);
  }

  /** A `frame` message. Makes one FrameView (a transferred buffer is a new object: accepted, §8.5). */
  receive(buf: ArrayBuffer, tick: number, eventCount: number): void {
    const l = this.layout;
    const words = new Uint32Array(buf);
    const t = l.telOffset >>> 2;
    const tel = this.tel;
    tel[CTRL.TICK_US_AVG] = words[t + POOL_TEL.TICK_US_AVG] as number;
    tel[CTRL.TICK_US_MAX] = words[t + POOL_TEL.TICK_US_MAX] as number;
    tel[CTRL.TICKS_DROPPED] = words[t + POOL_TEL.TICKS_DROPPED] as number;
    tel[CTRL.SNAPS_SKIPPED] = words[t + POOL_TEL.SNAPS_SKIPPED] as number;
    this.workerEventsLost = words[t + POOL_TEL.EVENTS_LOST] as number;
    this.queue.push(words, l.eventOffset >>> 2, eventCount);
    this.counters.lost = this.queue.lost + this.workerEventsLost;

    while (this.held >= POOL_HOLD_MAX) {
      if (!this.evictOldest()) break;
    }
    let s = 0;
    while (s < POOL_SIZE && (this.valid & (1 << s)) !== 0) s++;
    if (s === POOL_SIZE) {
      // Cannot happen with the hold cap; hand it straight back.
      this.counters.dropped++;
      this.giveBack(buf);
      return;
    }
    this.bufs[s] = buf;
    this.views[s] = new FrameView(buf, 0, l.slotBytes);
    this.ticks[s] = tick;
    this.valid |= 1 << s;
    this.held++;
  }

  acquire(nowMs: number, out: FramePair): boolean {
    if (this.valid === 0) return false;
    const idx = this.idx;
    selectPair(this.ticks, this.valid, this.clock.renderTick(nowMs), idx);
    this.usePrev = idx.prev;
    this.useCurr = idx.curr;
    out.prev = this.views[idx.prev] as FrameView;
    out.curr = this.views[idx.curr] as FrameView;
    out.alpha = idx.alpha;
    applyResync(out);
    const tp = this.ticks[idx.prev] as number;
    for (let s = 0; s < POOL_SIZE; s++) {
      if ((this.valid & (1 << s)) !== 0 && (this.ticks[s] as number) < tp) this.release(s);
    }
    return true;
  }

  /** Returns the oldest entry not in the last pair. */
  private evictOldest(): boolean {
    let best = -1;
    for (let s = 0; s < POOL_SIZE; s++) {
      if ((this.valid & (1 << s)) === 0 || s === this.usePrev || s === this.useCurr) continue;
      if (best < 0 || (this.ticks[s] as number) < (this.ticks[best] as number)) best = s;
    }
    if (best < 0) return false;
    this.counters.stale++;
    this.release(best);
    return true;
  }

  private release(s: number): void {
    const buf = this.bufs[s] as ArrayBuffer;
    this.bufs[s] = null;
    this.views[s] = null;
    this.valid &= ~(1 << s);
    this.held--;
    this.giveBack(buf);
  }

  dispose(): void {
    for (let s = 0; s < POOL_SIZE; s++) {
      this.bufs[s] = null;
      this.views[s] = null;
    }
    this.valid = 0;
    this.held = 0;
  }
}
