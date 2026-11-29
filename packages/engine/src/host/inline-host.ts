// Tier D (§8.5): the sim on the main thread. Same slot/input/event rings as tier A, over a plain
// ArrayBuffer (Atomics work on non-shared Int32Array), ticked from the rAF callback before `acquire`.
import { StaticView, type FrameView } from '@repo/contract';

import { SimClock } from '../clock/sim-clock';
import { RingSource } from '../frame/ring-source';
import { InputRingWriter } from '../shared/input-ring';
import type { NetDebugOp, NetDebugReply, NetListener } from '../net/net-types';
import type { ContractInfo } from '../shared/protocol';
import { RingPipeline } from '../shared/ring-pipeline';
import { WorkerFlag, computeSabLayout, writeCullRect, type SabLayout } from '../shared/sab-layout';
import { SimRunner, type SimConfig } from '../shared/sim-runner';
import { TickLoop } from '../shared/tick-loop';
import type { SimHost } from './sim-host';

export class InlineHost implements SimHost {
  readonly source: RingSource;
  readonly input: InputRingWriter;
  readonly contract: ContractInfo;
  readonly ctrl: Int32Array;
  readonly views: readonly FrameView[];
  private readonly ctrlF32: Float32Array;
  private readonly buf: ArrayBuffer;
  private readonly layout: SabLayout;
  private readonly ring: RingPipeline;
  private readonly loop: TickLoop;
  private readonly staticView: StaticView;
  private started = false;

  private constructor(
    private readonly runner: SimRunner,
    tickHz: number,
  ) {
    const m = runner.module;
    this.contract = { version: m.contractVersion(), lo: m.fingerprintLo(), hi: m.fingerprintHi() };
    this.layout = computeSabLayout(runner.slotBytes, runner.staticBytes);
    this.buf = new ArrayBuffer(this.layout.totalBytes);
    this.ring = new RingPipeline(runner, this.buf, this.layout, tickHz);
    this.loop = new TickLoop(tickHz, this.ring);
    this.ctrl = this.ring.control;
    this.ctrlF32 = new Float32Array(this.buf, 0, this.ctrl.length);
    this.source = new RingSource(this.buf, this.layout, new SimClock(0, tickHz));
    this.views = this.source.reader.views;
    this.input = new InputRingWriter(this.buf, this.layout);
    this.staticView = new StaticView(this.buf, this.layout.staticOffset, this.layout.staticBytes);
  }

  static async create(sim: SimConfig, onNet?: NetListener): Promise<InlineHost> {
    return new InlineHost(await SimRunner.create(sim, onNet), sim.tickHz);
  }

  /** Runs the due ticks (max 3 per frame, a larger backlog is dropped with a RESYNC). */
  beforeFrame(nowMs: number): void {
    if (!this.started) {
      // The clock starts with the first frame, not at load, so there is no backlog to drop.
      this.started = true;
      this.loop.start(nowMs);
      this.ring.setFlags(WorkerFlag.Running);
      return;
    }
    this.loop.runDue(nowMs);
  }

  afterFrame(): void {}

  /** Debug/tests: `n` ticks now, the last one writes a (RESYNC) snapshot; then the clock restarts. */
  stepTicks(n: number): void {
    this.started = true;
    this.loop.runTicks(n, performance.now());
  }

  /** Static is written once (one static_version in M3). */
  staticOf(): StaticView {
    return this.staticView;
  }

  setCullRect(cx: number, cy: number, halfW: number, halfH: number): void {
    writeCullRect(this.ctrl, this.ctrlF32, cx, cy, halfW, halfH);
  }

  setHidden(hidden: boolean): void {
    if (hidden === this.loop.paused) return;
    if (hidden) {
      this.loop.pause();
      this.ring.setFlags(WorkerFlag.Paused);
    } else {
      this.loop.resume(performance.now());
      this.ring.setFlags(WorkerFlag.Running);
    }
  }

  netReconnect(url: string, ticket: Uint8Array): void {
    this.runner.netReconnect(url, ticket);
  }

  netDebug(op: NetDebugOp): Promise<NetDebugReply> {
    return Promise.resolve(this.runner.netDebug(op));
  }

  dispose(): void {
    this.source.dispose();
    this.runner.dispose();
  }
}
