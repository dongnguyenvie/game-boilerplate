// Sim events worker → main (§8.3). The writer never waits: a slow reader loses the oldest events.
import { Event, type EventCursor } from '@repo/contract';

import { CTRL, controlView, type SabLayout } from './sab-layout';

const W = Event.WORDS;

export class EventRingWriter {
  private readonly ctrl: Int32Array;
  private readonly ring: Uint32Array;
  private readonly mask: number;

  constructor(sab: ArrayBufferLike, layout: SabLayout) {
    this.ctrl = controlView(sab);
    this.ring = new Uint32Array(sab, layout.eventOffset, layout.eventCap * W);
    this.mask = layout.eventCap - 1;
  }

  write(src: Uint32Array, count: number): void {
    if (count === 0) return;
    let w = Atomics.load(this.ctrl, CTRL.EV_WRITE) >>> 0;
    for (let e = 0; e < count; e++) {
      const o = (w & this.mask) * W;
      const s = e * W;
      for (let i = 0; i < W; i++) this.ring[o + i] = src[s + i] as number;
      w = (w + 1) >>> 0;
    }
    Atomics.store(this.ctrl, CTRL.EV_WRITE, w | 0);
  }
}

export class EventRingReader implements EventCursor {
  private readonly ctrl: Int32Array;
  private readonly ring: Uint32Array;
  private readonly cap: number;
  private read: number;
  private _lost = 0;

  constructor(sab: ArrayBufferLike, layout: SabLayout) {
    this.ctrl = controlView(sab);
    this.ring = new Uint32Array(sab, layout.eventOffset, layout.eventCap * W);
    this.cap = layout.eventCap;
    this.read = Atomics.load(this.ctrl, CTRL.EV_WRITE) >>> 0;
  }

  get lost(): number {
    return this._lost;
  }

  next(out: Uint32Array, _outF32: Float32Array): boolean {
    const w = Atomics.load(this.ctrl, CTRL.EV_WRITE) >>> 0;
    let gap = (w - this.read) >>> 0;
    if (gap === 0) return false;
    if (gap > this.cap) {
      this._lost += gap - this.cap;
      this.read = (w - this.cap) >>> 0;
      gap = this.cap;
    }
    const o = (this.read & (this.cap - 1)) * W;
    for (let i = 0; i < W; i++) out[i] = this.ring[o + i] as number;
    this.read = (this.read + 1) >>> 0;
    // The writer may have lapped this element during the copy; then the copy is torn: count and skip.
    const after = Atomics.load(this.ctrl, CTRL.EV_WRITE) >>> 0;
    if ((after - this.read) >>> 0 >= this.cap) {
      this._lost++;
      return this.next(out, _outF32);
    }
    return true;
  }
}
