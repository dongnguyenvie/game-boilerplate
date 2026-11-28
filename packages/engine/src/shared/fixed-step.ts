// Fixed-rate tick scheduling math (§8.4): tick n is due at epochMs + (n - epochTick) * 1000 / hz.

export const MAX_CATCH_UP = 3;

export class FixedStep {
  epochMs = 0;
  epochTick = 0;
  /** Ticks run so far (the sim's tick count). */
  tick = 0;
  readonly stepMs: number;

  constructor(readonly hz: number) {
    this.stepMs = 1000 / hz;
  }

  reset(nowMs: number): void {
    this.epochMs = nowMs;
    this.epochTick = this.tick;
  }

  /** When the next tick is due. */
  nextDueMs(): number {
    return this.epochMs + (this.tick + 1 - this.epochTick) * this.stepMs;
  }

  /** Ticks due at `nowMs`. */
  due(nowMs: number): number {
    const n = Math.floor((nowMs - this.epochMs) / this.stepMs) + this.epochTick - this.tick;
    return n > 0 ? n : 0;
  }
}
