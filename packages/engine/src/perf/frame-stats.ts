// Ring of the last 120 frame times; p50/p95 by a counting pass over a scratch copy (no allocation).

const N = 120;

export class FrameStats {
  private readonly ring = new Float64Array(N);
  private readonly scratch = new Float64Array(N);
  private n = 0;
  private at = 0;

  push(ms: number): void {
    this.ring[this.at] = ms;
    this.at = (this.at + 1) % N;
    if (this.n < N) this.n++;
  }

  /** Writes p50 and p95 into `out[0..2]`. */
  percentiles(out: Float64Array): void {
    const n = this.n;
    if (n === 0) {
      out[0] = out[1] = 0;
      return;
    }
    // Views are made only while the ring fills (the first 120 frames); after that nothing allocates.
    const full = n === N;
    const s = full ? this.scratch : this.scratch.subarray(0, n);
    s.set(full ? this.ring : this.ring.subarray(0, n));
    s.sort();
    out[0] = s[Math.floor(n * 0.5)] as number;
    out[1] = s[Math.min(n - 1, Math.floor(n * 0.95))] as number;
  }

  /** Mean frame interval → FPS. */
  fps(): number {
    if (this.n === 0) return 0;
    let sum = 0;
    for (let i = 0; i < this.n; i++) sum += this.ring[i] as number;
    return sum > 0 ? (1000 * this.n) / sum : 0;
  }
}
