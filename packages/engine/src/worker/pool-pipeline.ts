// Tier B per-tick work (§8.4): no SharedArrayBuffer. Inputs arrive in `input` messages, snapshots
// leave in pooled, transferred buffers (`frame`), main hands them back with `return`.
import { C, Event, FrameHeader } from '@repo/contract';

import { POOL_SIZE, POOL_TEL, type PoolLayout } from '../shared/pool-layout';
import type { SimRunner } from '../shared/sim-runner';
import type { TickPipeline } from '../shared/tick-loop';
import type { FromWorker } from '../shared/protocol';

const W = Event.WORDS;
const SEQ_MASK = 0x3fffffff;
const NO_CULL = 1e9;

export type PostFn = (msg: FromWorker, transfer: Transferable[]) => void;

interface PoolBuf {
  buf: ArrayBuffer;
  u8: Uint8Array;
  u32: Uint32Array;
}

export class PoolPipeline implements TickPipeline {
  private readonly runner: SimRunner;
  private readonly layout: PoolLayout;
  private readonly post: PostFn;
  /** Free buffers (a stack); `free[0..freeN)` are valid. */
  private readonly free: PoolBuf[] = [];
  private freeN = 0;
  private readonly transfer: Transferable[] = [];
  private readonly frameMsg: Extract<FromWorker, { t: 'frame' }>;
  private readonly cam = new Float32Array(4);
  private readonly pending: Uint32Array;
  private pendingN = 0;
  private readonly inputCap: number;
  /** Events of every tick since the last posted frame. */
  private readonly events: Uint32Array;
  private eventN = 0;
  private eventsLost = 0;
  private seq = 0;
  private snapsSkipped = 0;
  /** RESYNC of a tick whose snapshot found no free buffer: carried to the next frame. */
  private carryFlags = 0;
  private usAvg = 0;
  private usMax = 0;
  private dropped = 0;
  private readonly slotWords: number;
  private readonly telWord: number;
  private readonly eventWord: number;

  constructor(runner: SimRunner, layout: PoolLayout, post: PostFn) {
    this.runner = runner;
    this.layout = layout;
    this.post = post;
    this.inputCap = runner.inputCap();
    this.pending = new Uint32Array(this.inputCap * 4);
    this.events = new Uint32Array(layout.eventCap * W);
    this.slotWords = layout.slotBytes >>> 2;
    this.telWord = layout.telOffset >>> 2;
    this.eventWord = layout.eventOffset >>> 2;
    this.cam[2] = NO_CULL;
    this.cam[3] = NO_CULL;
    this.frameMsg = { t: 'frame', buf: new ArrayBuffer(0), tick: 0, eventCount: 0 };
    for (let i = 0; i < POOL_SIZE; i++) this.free.push(wrap(new ArrayBuffer(layout.totalBytes)));
    this.freeN = POOL_SIZE;
  }

  /** Commands and the cull rect from main; copied, the message is dropped after this. */
  pushInput(words: Uint32Array, count: number, cam: Float32Array): void {
    const room = this.inputCap - this.pendingN;
    const n = count < room ? count : room;
    const dst = this.pending;
    const at = this.pendingN * 4;
    for (let i = 0; i < n * 4; i++) dst[at + i] = words[i] as number;
    this.pendingN += n;
    this.cam[0] = cam[0] as number;
    this.cam[1] = cam[1] as number;
    this.cam[2] = cam[2] as number;
    this.cam[3] = cam[3] as number;
  }

  /** A buffer main is done with. A transfer arrives as a new object, so its views are rebuilt. */
  giveBack(buf: ArrayBuffer): void {
    if (buf.byteLength !== this.layout.totalBytes || this.freeN >= POOL_SIZE) return;
    this.free[this.freeN++] = wrap(buf);
  }

  tick(last: boolean, flags: number): number {
    const runner = this.runner;
    let n = 0;
    if (this.pendingN > 0) {
      const dst = runner.inputView();
      n = this.pendingN;
      const src = this.pending;
      for (let i = 0; i < n * 4; i++) dst[i] = src[i] as number;
      this.pendingN = 0;
    }
    const tick = runner.tick(n, this.cam, flags, last);
    this.appendEvents(runner.eventsView(), runner.eventCount());
    if (last) this.publish(tick, flags);
    return tick;
  }

  /** Tick 0 without stepping, so main has a frame (and a contract check) right after `ready`. */
  publishInitial(): void {
    this.runner.snapshot(this.cam, 0);
    this.publish(0, 0);
  }

  netWakeMs(): number {
    return this.runner.netWakeMs();
  }

  epoch(epochMs: number, epochTick: number): void {
    this.post({ t: 'epoch', epochMs, epochTick }, []);
  }

  telemetry(usAvg: number, usMax: number, dropped: number): void {
    this.usAvg = usAvg;
    this.usMax = usMax;
    this.dropped = dropped;
  }

  private appendEvents(src: Uint32Array, count: number): void {
    const room = this.layout.eventCap - this.eventN;
    const n = count < room ? count : room;
    if (count > n) this.eventsLost += count - n;
    const dst = this.events;
    const at = this.eventN * W;
    for (let i = 0; i < n * W; i++) dst[at + i] = src[i] as number;
    this.eventN += n;
  }

  private publish(tick: number, flags: number): void {
    if (this.freeN === 0) {
      // Main is behind: the sim keeps ticking, events keep accumulating, the snap waits.
      this.snapsSkipped++;
      this.carryFlags |= flags & C.HEADER_RESYNC;
      return;
    }
    const b = this.free[--this.freeN] as PoolBuf;
    const u32 = b.u32;
    b.u8.set(this.runner.snapshotBytes());
    // Never 0: renderers key uploads on seq, and 0 means "never written".
    const seq = (this.seq = this.seq >= SEQ_MASK ? 1 : this.seq + 1);
    u32[FrameHeader.SEQ_BEGIN] = seq;
    u32[this.slotWords - 1] = seq;
    if (this.carryFlags !== 0) {
      u32[FrameHeader.FLAGS] = (u32[FrameHeader.FLAGS] as number) | this.carryFlags;
      this.carryFlags = 0;
    }
    const t = this.telWord;
    u32[t + POOL_TEL.TICK_US_AVG] = Math.round(this.usAvg);
    u32[t + POOL_TEL.TICK_US_MAX] = Math.round(this.usMax);
    u32[t + POOL_TEL.TICKS_DROPPED] = this.dropped;
    u32[t + POOL_TEL.SNAPS_SKIPPED] = this.snapsSkipped;
    u32[t + POOL_TEL.EVENTS_LOST] = this.eventsLost;
    const ev = this.events;
    const e0 = this.eventWord;
    const words = this.eventN * W;
    for (let i = 0; i < words; i++) u32[e0 + i] = ev[i] as number;

    const m = this.frameMsg;
    m.buf = b.buf;
    m.tick = tick;
    m.eventCount = this.eventN;
    this.eventN = 0;
    this.transfer[0] = b.buf;
    this.post(m, this.transfer);
    this.transfer.length = 0;
    b.buf = EMPTY;
  }
}

const EMPTY = new ArrayBuffer(0);

function wrap(buf: ArrayBuffer): PoolBuf {
  return { buf, u8: new Uint8Array(buf), u32: new Uint32Array(buf) };
}
