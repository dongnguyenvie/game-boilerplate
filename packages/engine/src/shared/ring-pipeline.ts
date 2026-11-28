// Per-tick work over a ring buffer (§8.2–8.4): tier A (SharedArrayBuffer, in the worker) and tier D
// (plain ArrayBuffer, on main). Drains the input ring, ticks the sim, copies events every tick and
// commits the last due tick's snapshot into the slot ring.
import { EventRingWriter } from './event-ring';
import { InputRingReader } from './input-ring';
import { CTRL, controlView, initControl, type SabLayout } from './sab-layout';
import type { SimRunner } from './sim-runner';
import { SlotRingWriter } from './slot-ring';
import type { TickPipeline } from './tick-loop';

/** Wide open until main sends the first cull rect. */
const NO_CULL = 1e9;

export class RingPipeline implements TickPipeline {
  private readonly runner: SimRunner;
  private readonly ctrl: Int32Array;
  private readonly ctrlF32: Float32Array;
  private readonly ctrlF64: Float64Array;
  private readonly writer: SlotRingWriter;
  private readonly inputs: InputRingReader;
  private readonly events: EventRingWriter;
  private readonly cam = new Float32Array(4);
  private readonly inputCap: number;

  /** Fills control, static and every slot header, then publishes tick 0. */
  constructor(runner: SimRunner, buf: ArrayBufferLike, layout: SabLayout, tickHz: number) {
    this.runner = runner;
    this.ctrl = controlView(buf);
    this.ctrlF32 = new Float32Array(buf, 0, this.ctrl.length);
    this.ctrlF64 = new Float64Array(buf, 0, this.ctrl.length >>> 1);
    initControl(this.ctrl, layout, tickHz);
    this.ctrlF32[CTRL.HALF_W] = NO_CULL;
    this.ctrlF32[CTRL.HALF_H] = NO_CULL;

    new Uint8Array(buf, layout.staticOffset, runner.staticBytes).set(runner.staticBytesView());
    Atomics.store(this.ctrl, CTRL.STATIC_VERSION, runner.staticVersion());

    // Every slot gets the header (main builds its FrameViews from it); seq stays 0, so none is
    // intact until committed. Then tick 0 is published.
    this.readCam();
    runner.snapshot(this.cam, 0);
    const img = runner.snapshotBytes();
    for (const off of layout.slotOffsets) new Uint8Array(buf, off, layout.slotBytes).set(img);
    this.writer = new SlotRingWriter(buf, layout);
    this.writer.commit(this.writer.begin(), img);

    this.inputs = new InputRingReader(buf, layout);
    this.events = new EventRingWriter(buf, layout);
    this.inputCap = runner.inputCap();
  }

  get control(): Int32Array {
    return this.ctrl;
  }

  setFlags(flags: number): void {
    Atomics.store(this.ctrl, CTRL.WORKER_FLAGS, flags);
  }

  tick(last: boolean, flags: number): number {
    const runner = this.runner;
    const n = this.inputs.drainInto(runner.inputView(), this.inputCap);
    if (last) this.readCam();
    const tick = runner.tick(n, this.cam, flags, last);
    this.events.write(runner.eventsView(), runner.eventCount());
    if (last) this.writer.commit(this.writer.begin(), runner.snapshotBytes());
    return tick;
  }

  netWakeMs(): number {
    return this.runner.netWakeMs();
  }

  /** Seqlock: EPOCH_SEQ is odd while words 8–10 are written. */
  epoch(epochMs: number, epochTick: number): void {
    const ctrl = this.ctrl;
    Atomics.add(ctrl, CTRL.EPOCH_SEQ, 1);
    this.ctrlF64[CTRL.EPOCH_MS_F64] = epochMs;
    Atomics.store(ctrl, CTRL.EPOCH_TICK, epochTick | 0);
    Atomics.add(ctrl, CTRL.EPOCH_SEQ, 1);
  }

  telemetry(usAvg: number, usMax: number, dropped: number): void {
    const ctrl = this.ctrl;
    Atomics.store(ctrl, CTRL.TICK_US_AVG, Math.round(usAvg));
    Atomics.store(ctrl, CTRL.TICK_US_MAX, Math.round(usMax));
    Atomics.store(ctrl, CTRL.TICKS_DROPPED, dropped);
  }

  private readCam(): void {
    const f = this.ctrlF32;
    this.cam[0] = f[CTRL.CAM_X] as number;
    this.cam[1] = f[CTRL.CAM_Y] as number;
    this.cam[2] = f[CTRL.HALF_W] as number;
    this.cam[3] = f[CTRL.HALF_H] as number;
  }
}
