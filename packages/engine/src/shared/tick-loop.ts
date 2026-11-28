// The fixed-step tick loop shared by every tier (§8.4): runs the due ticks (max 3 per wakeup), drops
// a larger backlog with a RESYNC, pauses while the tab is hidden and resumes without catch-up. The
// pipeline does the per-tick work; this class owns only timing, flags and telemetry.
import { C } from '@repo/contract';

import { FixedStep, MAX_CATCH_UP } from './fixed-step';

/** Largest forward tick move per pipeline tick re-anchored without a RESYNC (online runs ≤ 4 per call). */
const MAX_TICK_STEP = 4;

export interface TickPipeline {
  /** One tick. `last` = the last due tick of this wakeup: it writes and publishes the snapshot. */
  tick(last: boolean, flags: number): number;
  /** A new epoch (start, backlog drop, resume): seqlock in A/D, `epoch` message in B. */
  epoch(epochMs: number, epochTick: number): void;
  /** After each wakeup that ran ticks. `dropped` is the running total. */
  telemetry(usAvg: number, usMax: number, dropped: number): void;
  /**
   * Online: the net session's next tick deadline (ms), 0 while it is not running. Its clock runs at
   * the lead controller's rate, off the fixed grid, so the loop wakes on it instead.
   */
  netWakeMs?(): number;
}

/** Online: the epoch follows the net clock once the fixed grid is this far off it. */
const NET_EPOCH_SLACK_MS = 2;

export class TickLoop {
  readonly step: FixedStep;
  private readonly pipeline: TickPipeline;
  private resync = false;
  private _paused = false;
  private usAvg = 0;
  private usMax = 0;
  private dropped = 0;
  /**
   * Online only (the offline tick moves by exactly 1): the pipeline's tick moved by other than 1,
   * so the epoch is re-anchored; `snap` when it moved backwards or by more than MAX_TICK_STEP.
   */
  private jumped = false;
  private snap = false;

  constructor(tickHz: number, pipeline: TickPipeline) {
    this.step = new FixedStep(tickHz);
    this.pipeline = pipeline;
  }

  get paused(): boolean {
    return this._paused;
  }

  start(nowMs: number): void {
    this.restart(nowMs, false);
  }

  pause(): void {
    this._paused = true;
  }

  /** No catch-up after a hidden tab: restart the clock now and snap on the next snapshot. */
  resume(nowMs: number): void {
    this._paused = false;
    this.restart(nowMs, true);
  }

  /**
   * When the next wakeup is due. Online the net session steps on its own deadlines (the lead
   * controller stretches or shrinks its ticks by up to 3 %): waking on the fixed grid instead
   * delayed each tick and the input it sends by up to one step (lead swinging ±1 tick, late inputs).
   */
  nextWakeMs(): number {
    const net = this.pipeline.netWakeMs?.() ?? 0;
    return net > 0 ? net : this.step.nextDueMs();
  }

  /** Runs the ticks due at `nowMs`; returns how many ran. */
  runDue(nowMs: number): number {
    if (this._paused) return 0;
    const net = this.pipeline.netWakeMs?.() ?? 0;
    if (net > 0) return this.runNet(nowMs, net);
    let due = this.step.due(nowMs);
    if (due === 0) return 0;
    let drop = 0;
    if (due > MAX_CATCH_UP) {
      drop = due - MAX_CATCH_UP;
      due = MAX_CATCH_UP;
    }
    this.run(due);
    if (drop > 0) {
      this.dropped += drop;
      this.jumped = false;
      this.snap = false;
      this.restart(nowMs, true);
    } else if (this.jumped) {
      this.jumped = false;
      this.restart(nowMs, this.snap);
      this.snap = false;
    }
    this.pipeline.telemetry(this.usAvg, this.usMax, this.dropped);
    return due;
  }

  /** Online: one pipeline tick (the session runs all its due ticks); the epoch tracks the net clock. */
  private runNet(nowMs: number, dueMs: number): number {
    if (nowMs < dueMs) return 0;
    const before = this.step.tick;
    this.run(1);
    const moved = this.step.tick - before;
    const snap = this.snap;
    this.jumped = false;
    this.snap = false;
    // The tick that just ran was due at `dueMs`; re-anchor when the grid drifted off it (rate
    // changes), the tick jumped, or a rollback/resync moved it backwards.
    const gridMs = this.step.epochMs + (this.step.tick - this.step.epochTick) * this.step.stepMs;
    if (snap || moved !== 1 || Math.abs(gridMs - dueMs) > NET_EPOCH_SLACK_MS) {
      this.step.epochMs = dueMs;
      this.step.epochTick = this.step.tick;
      if (snap) this.resync = true;
      this.pipeline.epoch(this.step.epochMs, this.step.epochTick);
    }
    this.pipeline.telemetry(this.usAvg, this.usMax, this.dropped);
    return moved > 0 ? moved : 0;
  }

  /** Debug/tests (tier D `stepTicks`): `n` ticks now, the last writes a snapshot; then the clock restarts. */
  runTicks(n: number, nowMs: number): void {
    if (n <= 0) return;
    this.resync = true;
    this.run(n);
    this.jumped = false;
    this.snap = false;
    this.restart(nowMs, false);
    this.pipeline.telemetry(this.usAvg, this.usMax, this.dropped);
  }

  private run(n: number): void {
    const step = this.step;
    const pipeline = this.pipeline;
    for (let i = 0; i < n; i++) {
      const t0 = performance.now();
      const last = i === n - 1;
      const flags = last && this.resync ? C.HEADER_RESYNC : 0;
      const prev = step.tick;
      step.tick = pipeline.tick(last, flags);
      const moved = step.tick - prev;
      if (moved !== 1) {
        this.jumped = true;
        if (moved < 0 || moved > MAX_TICK_STEP) this.snap = true;
      }
      if (last) this.resync = false;
      const us = (performance.now() - t0) * 1000;
      this.usAvg = this.usAvg === 0 ? us : this.usAvg * 0.95 + us * 0.05;
      if (us > this.usMax) this.usMax = us;
    }
  }

  private restart(nowMs: number, resync: boolean): void {
    this.step.reset(nowMs);
    if (resync) this.resync = true;
    this.pipeline.epoch(this.step.epochMs, this.step.epochTick);
  }
}
