// Net stats under the scoreboard (online only; layout in hud.css): state, RTT, jitter, lead,
// rollbacks, resyncs, a reconnect banner, and a 30 s graph (4 Hz samples, redrawn at 1 Hz) of RTT,
// lead and rollback ticks.
import { NetState, type NetInfo } from '@repo/engine';

const NAMES = ['idle', 'connecting', 'loading', 'running', 'resyncing', 'closed'];
/** 30 s at the 4 Hz info rate. */
const SAMPLES = 120;
/**
 * The graph is redrawn once a second. A redraw walks 240 points, and a function this rarely called
 * stays unoptimized, so every number it computes is a heap allocation.
 */
const SAMPLES_PER_DRAW = 4;
const GRAPH_W = 240;
const GRAPH_H = 48;
const RTT_COLOR = '#4c9be8';
const LEAD_COLOR = '#76b041';
const ROLLBACK_COLOR = '#e4572e';

export class NetOverlay {
  private readonly el: HTMLDivElement;
  private readonly text: HTMLDivElement;
  private readonly banner: HTMLDivElement;
  private readonly ctx: CanvasRenderingContext2D | null;
  private readonly rtt = new Float32Array(SAMPLES);
  private readonly lead = new Float32Array(SAMPLES);
  private readonly rollback = new Float32Array(SAMPLES);
  private head = 0;
  private count = 0;
  private lastRollbackTicks = -1;
  /** What the DOM shows, so an unchanged value is not written again. */
  private shownText = '';
  private shownBanner: string | null = null;

  constructor(root: HTMLElement) {
    this.el = document.createElement('div');
    this.el.id = 'net-stats';
    this.banner = document.createElement('div');
    this.banner.style.cssText = 'color:#f2c14e;display:none';
    this.text = document.createElement('div');
    const canvas = document.createElement('canvas');
    canvas.width = GRAPH_W;
    canvas.height = GRAPH_H;
    canvas.style.cssText = `display:block;width:${GRAPH_W}px;height:${GRAPH_H}px;margin-top:4px`;
    this.ctx = canvas.getContext('2d');
    const legend = document.createElement('div');
    legend.innerHTML =
      `<span style="color:${RTT_COLOR}">rtt</span> <span style="color:${LEAD_COLOR}">lead</span> ` +
      `<span style="color:${ROLLBACK_COLOR}">rollback ticks</span>`;
    this.el.append(this.banner, this.text, canvas, legend);
    root.append(this.el);
  }

  /** A line above the stats (reconnect progress); `null` hides it. */
  setBanner(msg: string | null): void {
    if (msg === this.shownBanner) return;
    this.shownBanner = msg;
    this.banner.textContent = msg ?? '';
    this.banner.style.display = msg ? 'block' : 'none';
  }

  update(info: NetInfo): void {
    const s = info.stats;
    const lines = [
      `net ${NAMES[info.state] ?? info.state}${info.state === NetState.Closed ? ` (${info.wsClose}/${s.close})` : ''}`,
      `slot ${s.slot}  ${s.tickHz} Hz`,
      `rtt ${(s.rttUs / 1000).toFixed(1)} ms  jitter ${(s.jitterUs / 1000).toFixed(1)}`,
      `lead ${(s.leadUs / 1000).toFixed(1)}/${(s.leadTargetUs / 1000).toFixed(1)} ms  rate ${s.rate.toFixed(3)}`,
      `tick ${s.confirmedTick} → ${s.predictedTick}`,
      `rollbacks ${s.rollbacks} (${s.rollbackTicks} t, max ${s.maxDepth})  stalls ${s.stalls}`,
      `input delay ${s.inputDelay} t  window ${s.window} t`,
      `resyncs ${s.resyncs}  in ${(s.bytesIn / 1024).toFixed(0)} KiB  out ${(s.bytesOut / 1024).toFixed(0)} KiB`,
    ];
    if (s.ended) lines.push(`match ended, winner ${s.winner}`);
    const text = lines.join('\n');
    if (text !== this.shownText) {
      this.shownText = text;
      this.text.textContent = text;
    }
    if (info.state === NetState.Running) this.sample(s.rttUs / 1000, s.leadUs / 1000, s.rollbackTicks);
  }

  private sample(rttMs: number, leadMs: number, rollbackTicks: number): void {
    const i = this.head;
    this.rtt[i] = rttMs;
    this.lead[i] = leadMs;
    this.rollback[i] = this.lastRollbackTicks < 0 ? 0 : Math.max(0, rollbackTicks - this.lastRollbackTicks);
    this.lastRollbackTicks = rollbackTicks;
    this.head = (i + 1) % SAMPLES;
    this.count = Math.min(this.count + 1, SAMPLES);
    if (i % SAMPLES_PER_DRAW === 0) this.draw();
  }

  private draw(): void {
    const g = this.ctx;
    if (!g) return;
    g.clearRect(0, 0, GRAPH_W, GRAPH_H);
    const n = this.count;
    const start = (this.head - n + SAMPLES) % SAMPLES;
    const dx = GRAPH_W / SAMPLES;
    let maxMs = 20;
    let maxRb = 4;
    for (let k = 0; k < n; k++) {
      const j = (start + k) % SAMPLES;
      maxMs = Math.max(maxMs, this.rtt[j] as number, Math.abs(this.lead[j] as number));
      maxRb = Math.max(maxRb, this.rollback[j] as number);
    }
    g.fillStyle = ROLLBACK_COLOR;
    for (let k = 0; k < n; k++) {
      const h = ((this.rollback[(start + k) % SAMPLES] as number) / maxRb) * GRAPH_H;
      if (h > 0) g.fillRect(k * dx, GRAPH_H - h, Math.max(1, dx - 0.5), h);
    }
    this.line(this.rtt, start, n, dx, maxMs, RTT_COLOR);
    this.line(this.lead, start, n, dx, maxMs, LEAD_COLOR);
  }

  private line(series: Float32Array, start: number, n: number, dx: number, max: number, color: string): void {
    const g = this.ctx as CanvasRenderingContext2D;
    g.strokeStyle = color;
    g.lineWidth = 1;
    g.beginPath();
    for (let k = 0; k < n; k++) {
      const v = Math.max(0, series[(start + k) % SAMPLES] as number);
      const y = GRAPH_H - 1 - (v / max) * (GRAPH_H - 2);
      if (k === 0) g.moveTo(0, y);
      else g.lineTo(k * dx, y);
    }
    g.stroke();
  }

  dispose(): void {
    this.el.remove();
  }
}
