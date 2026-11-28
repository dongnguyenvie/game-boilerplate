// Tier A/D frame source over the SAB slot ring (§8.2 reader protocol, §8.5).
import type { EventCursor } from '@repo/contract';

import type { SimClock } from '../clock/sim-clock';
import { EventRingReader } from '../shared/event-ring';
import { SLOT_COUNT, controlView, type SabLayout } from '../shared/sab-layout';
import { SlotRingReader } from '../shared/slot-ring';
import {
  applyResync,
  selectPair,
  type FramePair,
  type FrameSource,
  type PairIndex,
  type SourceCounters,
} from './frame-source';

export class RingSource implements FrameSource {
  readonly events: EventCursor;
  readonly counters: SourceCounters = { torn: 0, stale: 0, lost: 0, dropped: 0 };
  readonly reader: SlotRingReader;
  private readonly eventReader: EventRingReader;
  private readonly ticks = new Float64Array(SLOT_COUNT);
  private readonly seqs = new Int32Array(SLOT_COUNT);
  private readonly idx: PairIndex = { prev: -1, curr: -1, alpha: 1 };
  private hasLast = false;
  private lastPrev = 0;
  private lastCurr = 0;
  private lastAlpha = 1;
  private readonly clock: SimClock;
  private readonly ctrl: Int32Array;
  private readonly ctrlF64: Float64Array;

  constructor(sab: ArrayBufferLike, layout: SabLayout, clock: SimClock) {
    this.clock = clock;
    this.ctrl = controlView(sab);
    this.ctrlF64 = new Float64Array(sab, 0, this.ctrl.length >>> 1);
    this.reader = new SlotRingReader(sab, layout);
    this.eventReader = new EventRingReader(sab, layout);
    this.events = this.eventReader;
  }

  acquire(nowMs: number, out: FramePair): boolean {
    const r = this.reader;
    this.counters.lost = this.eventReader.lost;
    if (r.latest() < 0) return false;

    let valid = 0;
    for (let s = 0; s < SLOT_COUNT; s++) {
      if (!r.intact(s)) continue;
      this.seqs[s] = r.seqOf(s);
      this.ticks[s] = r.tickOf(s);
      valid |= 1 << s;
    }
    const idx = this.idx;
    // The epoch moves on start, backlog drops and resume after a hidden tab (seqlock, one load if not).
    this.clock.syncFrom(this.ctrl, this.ctrlF64);
    if (valid !== 0) selectPair(this.ticks, valid, this.clock.renderTick(nowMs), idx);

    let ok = valid !== 0;
    if (ok) {
      const mask = (1 << idx.prev) | (1 << idx.curr);
      const got = r.hold(mask);
      ok = got === mask && this.unchanged(idx.prev) && this.unchanged(idx.curr);
      if (!ok && got !== mask) this.counters.stale++;
      else if (!ok) this.counters.torn++;
    }
    if (!ok) {
      if (!this.hasLast) return false;
      // Keep last frame's pair; it is still held from the previous hold().
      const lastMask = (1 << this.lastPrev) | (1 << this.lastCurr);
      if (r.hold(lastMask) !== lastMask || !r.intact(this.lastPrev) || !r.intact(this.lastCurr)) return false;
      out.prev = r.views[this.lastPrev]!;
      out.curr = r.views[this.lastCurr]!;
      out.alpha = this.lastAlpha;
      out.resync = false;
      return true;
    }
    this.hasLast = true;
    this.lastPrev = idx.prev;
    this.lastCurr = idx.curr;
    this.lastAlpha = idx.alpha;
    out.prev = r.views[idx.prev]!;
    out.curr = r.views[idx.curr]!;
    out.alpha = idx.alpha;
    if (applyResync(out)) this.clock.readEpochFrom(this.ctrl, this.ctrlF64);
    return true;
  }

  /** Still intact, same seq and tick as when selected (the writer did not reuse it meanwhile). */
  private unchanged(s: number): boolean {
    const r = this.reader;
    return r.intact(s) && r.seqOf(s) === this.seqs[s] && r.tickOf(s) === this.ticks[s];
  }

  dispose(): void {
    this.reader.hold(0);
  }
}
