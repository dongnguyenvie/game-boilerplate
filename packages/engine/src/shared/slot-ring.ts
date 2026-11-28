// The 4-slot snapshot ring with seq stamps and the HELD/WRITING handshake (§8.2).
import { FrameHeader, FrameView } from '@repo/contract';

import { CTRL, SLOT_COUNT, controlView, type SabLayout } from './sab-layout';

const SEQ_MASK = 0x3fffffff;

export class SlotRingWriter {
  private readonly ctrl: Int32Array;
  /** Word views of each slot, made once. */
  private readonly slots: Uint32Array[] = [];
  /** Byte views of each slot body (bytes 4 .. slotBytes - 4). */
  private readonly bodies: Uint8Array[] = [];
  private readonly trailer: number;
  private seq = 0;
  /** The last `src` and its body view: the sim hands over the same array until memory grows. */
  private src: Uint8Array | null = null;
  private srcBody: Uint8Array | null = null;

  constructor(sab: ArrayBufferLike, layout: SabLayout) {
    this.ctrl = controlView(sab);
    for (const off of layout.slotOffsets) {
      this.slots.push(new Uint32Array(sab, off, layout.slotBytes >>> 2));
      this.bodies.push(new Uint8Array(sab, off + 4, layout.slotBytes - 8));
    }
    this.trailer = (layout.slotBytes >>> 2) - 1;
  }

  /** Picks a slot that is neither the latest nor held, claims it in WRITING, re-checks HELD. */
  begin(): number {
    const ctrl = this.ctrl;
    const latest = Atomics.load(ctrl, CTRL.LATEST);
    const latestSlot = latest < 0 ? -1 : latest & 3;
    let held = Atomics.load(ctrl, CTRL.HELD);
    let cand = pick(latestSlot, held, -1);
    for (let i = 0; i < SLOT_COUNT; i++) {
      Atomics.store(ctrl, CTRL.WRITING, cand);
      held = Atomics.load(ctrl, CTRL.HELD);
      if ((held & (1 << cand)) === 0) break;
      cand = pick(latestSlot, held, cand);
    }
    return cand;
  }

  /** `src` is the whole slot image (wasm memory); its seq words are ignored. */
  commit(slot: number, src: Uint8Array): void {
    const seq = (this.seq = (this.seq + 1) & SEQ_MASK);
    const u32 = this.slots[slot] as Uint32Array;
    Atomics.store(u32, FrameHeader.SEQ_BEGIN, seq);
    if (this.src !== src) {
      this.src = src;
      this.srcBody = src.subarray(4, src.length - 4);
    }
    (this.bodies[slot] as Uint8Array).set(this.srcBody as Uint8Array);
    Atomics.store(u32, this.trailer, seq);
    Atomics.store(this.ctrl, CTRL.LATEST, slot | (seq << 2));
    Atomics.store(this.ctrl, CTRL.WRITING, -1);
  }
}

/** First slot != latest and not held, starting after `after` (wraps). Held by main ≤ 2 slots, so one exists. */
function pick(latest: number, held: number, after: number): number {
  for (let i = 1; i <= SLOT_COUNT; i++) {
    const s = (after + i + SLOT_COUNT) % SLOT_COUNT;
    if (s !== latest && (held & (1 << s)) === 0) return s;
  }
  return (latest + 1) & 3;
}

export class SlotRingReader {
  readonly views: readonly FrameView[];
  private readonly ctrl: Int32Array;
  private readonly slots: Uint32Array[] = [];
  private readonly trailer: number;

  constructor(sab: ArrayBufferLike, layout: SabLayout) {
    this.ctrl = controlView(sab);
    const views: FrameView[] = [];
    for (const off of layout.slotOffsets) {
      this.slots.push(new Uint32Array(sab, off, layout.slotBytes >>> 2));
      views.push(new FrameView(sab, off, layout.slotBytes));
    }
    this.views = views;
    this.trailer = (layout.slotBytes >>> 2) - 1;
  }

  /** Raw `LATEST` word: `slot | seq << 2`, or -1. */
  latestWord(): number {
    return Atomics.load(this.ctrl, CTRL.LATEST);
  }

  latest(): number {
    const w = this.latestWord();
    return w < 0 ? -1 : w & 3;
  }

  tickOf(slot: number): number {
    return Atomics.load(this.slots[slot] as Uint32Array, FrameHeader.TICK);
  }

  /** Stores HELD, then loads WRITING; returns `mask` minus a slot being written. */
  hold(mask: number): number {
    Atomics.store(this.ctrl, CTRL.HELD, mask);
    const w = Atomics.load(this.ctrl, CTRL.WRITING);
    return w < 0 ? mask : mask & ~(1 << w);
  }

  seqOf(slot: number): number {
    return Atomics.load(this.slots[slot] as Uint32Array, FrameHeader.SEQ_BEGIN);
  }

  /** seq_begin == seq_end and non-zero (a slot never written has seq 0). */
  intact(slot: number): boolean {
    const u32 = this.slots[slot] as Uint32Array;
    const b = Atomics.load(u32, FrameHeader.SEQ_BEGIN);
    return b !== 0 && b === Atomics.load(u32, this.trailer);
  }
}
