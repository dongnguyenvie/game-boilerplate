// Command ring main → worker (§8.3). u32 wrapping indices, power-of-two cap.
import { Command } from '@repo/contract';

import { CTRL, controlView, type SabLayout } from './sab-layout';

const W = Command.WORDS;

export class InputRingWriter {
  private readonly ctrl: Int32Array;
  private readonly ring: Uint32Array;
  private readonly mask: number;
  private _dropped = 0;

  constructor(sab: ArrayBufferLike, layout: SabLayout) {
    this.ctrl = controlView(sab);
    this.ring = new Uint32Array(sab, layout.inputOffset, layout.inputCap * W);
    this.mask = layout.inputCap - 1;
  }

  get dropped(): number {
    return this._dropped;
  }

  push(src: Uint32Array, at: number): boolean {
    const head = Atomics.load(this.ctrl, CTRL.IN_HEAD) >>> 0;
    const tail = Atomics.load(this.ctrl, CTRL.IN_TAIL) >>> 0;
    if ((head - tail) >>> 0 > this.mask) {
      this._dropped++;
      return false;
    }
    const o = (head & this.mask) * W;
    for (let i = 0; i < W; i++) this.ring[o + i] = src[at + i] as number;
    Atomics.store(this.ctrl, CTRL.IN_HEAD, (head + 1) | 0);
    return true;
  }
}

export class InputRingReader {
  private readonly ctrl: Int32Array;
  private readonly ring: Uint32Array;
  private readonly mask: number;

  constructor(sab: ArrayBufferLike, layout: SabLayout) {
    this.ctrl = controlView(sab);
    this.ring = new Uint32Array(sab, layout.inputOffset, layout.inputCap * W);
    this.mask = layout.inputCap - 1;
  }

  drainInto(dst: Uint32Array, max: number): number {
    const head = Atomics.load(this.ctrl, CTRL.IN_HEAD) >>> 0;
    let tail = Atomics.load(this.ctrl, CTRL.IN_TAIL) >>> 0;
    let n = 0;
    while (tail !== head && n < max) {
      const o = (tail & this.mask) * W;
      const d = n * W;
      for (let i = 0; i < W; i++) dst[d + i] = this.ring[o + i] as number;
      tail = (tail + 1) >>> 0;
      n++;
    }
    Atomics.store(this.ctrl, CTRL.IN_TAIL, tail | 0);
    return n;
  }
}
