// createEngine and the rAF frame pipeline (§8.6).
import {
  ContractMismatch,
  FINGERPRINT_HI,
  FINGERPRINT_LO,
  FrameHeader,
  RENDER_CONTRACT_VERSION,
  type EventCursor,
  type FrameView,
  type StaticView,
} from '@repo/contract';

import type { FramePair } from './frame/frame-source';
import { InlineHost } from './host/inline-host';
import type { SimHost } from './host/sim-host';
import { TierAHost, TierBHost, type FatalFn } from './host/worker-host';
import { ActionState } from './input/actions';
import { InputSampler } from './input/input-sampler';
import { FrameStats } from './perf/frame-stats';
import type { RendererAdapter, RendererOptions } from './render/adapter';
import { CTRL } from './shared/sab-layout';
import type { NetDebugOp, NetDebugReply, NetListener } from './net/net-types';
import type { SimConfig } from './shared/sim-runner';
import { detectTier, type Tier } from './tier/detect';

export interface EngineFatal {
  kind: 'contract' | 'worker' | 'renderer' | 'unsupported';
  message: string;
  stack?: string;
}

export interface EnginePerf {
  fps: number;
  frameP50: number;
  frameP95: number;
  acquireMs: number;
  drawMs: number;
  tickUsAvg: number;
  tickUsMax: number;
  ticksDropped: number;
  snapsSkipped: number;
  torn: number;
  stale: number;
  eventsLost: number;
  inputDropped: number;
  /** Counted only with `profile`: draws whose prev or curr slot changed while it was being read. */
  tornDraws: number;
}

export interface FrameContext {
  readonly pair: FramePair;
  readonly nowMs: number;
  readonly frameMs: number;
  readonly events: EventCursor;
  readonly static: StaticView | null;
  readonly perf: EnginePerf;
  readonly tier: Tier;
}

export interface EngineOptions {
  canvas: HTMLCanvasElement;
  /** A promise lets the sim start while the renderer's code is still downloading. */
  renderer: RendererAdapter | Promise<RendererAdapter>;
  rendererOptions: RendererOptions;
  sim: SimConfig;
  /** Default `detectTier()`. */
  tier?: Tier;
  /** The player this client controls. Default 0. */
  localPlayer?: number;
  /** Debug/tests: `performance.measure` marks per frame (`frame:*`) and the `tornDraws` check. */
  profile?: boolean;
  onFrame(ctx: FrameContext): void;
  onFatal(err: EngineFatal): void;
  /** Online (`sim.net`): connection state and net stats, on changes and at 4 Hz. */
  onNet?: NetListener;
}

export interface Engine {
  readonly tier: Tier;
  readonly input: InputSampler;
  /** World-space cull rect including margin. */
  setCullRect(cx: number, cy: number, halfW: number, halfH: number): void;
  start(): void;
  stop(): void;
  dispose(): void;
  stepTicks?(n: number): void;
  /** Online: reconnect the same session with a new ticket (no reboot; the room resumes it). */
  netReconnect(url: string, ticket: Uint8Array): void;
  /** Agent debug (docs/debug.md): the sim's desync dump, or a forced desync. */
  netDebug(op: NetDebugOp): Promise<NetDebugReply>;
}

class EngineImpl implements Engine {
  readonly input: InputSampler;
  private readonly perf: EnginePerf = {
    fps: 0,
    frameP50: 0,
    frameP95: 0,
    acquireMs: 0,
    drawMs: 0,
    tickUsAvg: 0,
    tickUsMax: 0,
    ticksDropped: 0,
    snapsSkipped: 0,
    torn: 0,
    stale: 0,
    eventsLost: 0,
    inputDropped: 0,
    tornDraws: 0,
  };
  private readonly pair: FramePair;
  private readonly ctx: {
    pair: FramePair;
    nowMs: number;
    frameMs: number;
    events: EventCursor;
    static: StaticView | null;
    perf: EnginePerf;
    tier: Tier;
  };
  private readonly frameStats = new FrameStats();
  private readonly pct = new Float64Array(2);
  private raf = 0;
  private running = false;
  private disposed = false;
  private lastNow = 0;
  private lastStatic = -1;
  private contractChecked = false;
  private framesSincePct = 0;

  constructor(
    readonly tier: Tier,
    private readonly host: SimHost,
    private readonly opts: EngineOptions,
    private readonly renderer: RendererAdapter,
  ) {
    const v0 = host.views[0] as FrameView;
    this.pair = { prev: v0, curr: v0, alpha: 1, resync: false };
    this.ctx = {
      pair: this.pair,
      nowMs: 0,
      frameMs: 0,
      events: host.source.events,
      static: null,
      perf: this.perf,
      tier,
    };
    this.input = new InputSampler(new ActionState(), host.input, opts.localPlayer ?? 0);
    document.addEventListener('visibilitychange', this.onVisibility);
    if (host.stepTicks) this.stepTicks = (n: number): void => host.stepTicks?.(n);
  }

  stepTicks?: (n: number) => void;

  setCullRect(cx: number, cy: number, halfW: number, halfH: number): void {
    this.host.setCullRect(cx, cy, halfW, halfH);
  }

  netReconnect(url: string, ticket: Uint8Array): void {
    if (!this.disposed) this.host.netReconnect(url, ticket);
  }

  netDebug(op: NetDebugOp): Promise<NetDebugReply> {
    return this.disposed ? Promise.resolve(null) : this.host.netDebug(op);
  }

  start(): void {
    if (this.running || this.disposed) return;
    this.running = true;
    // A page opened in a background tab gets no visibilitychange until it is shown.
    if (document.hidden) this.host.setHidden(true);
    this.lastNow = performance.now();
    this.raf = requestAnimationFrame(this.frame);
  }

  stop(): void {
    this.running = false;
    cancelAnimationFrame(this.raf);
  }

  dispose(): void {
    if (this.disposed) return;
    this.stop();
    this.disposed = true;
    document.removeEventListener('visibilitychange', this.onVisibility);
    this.host.dispose();
    this.renderer.dispose();
  }

  fatal(err: EngineFatal): void {
    this.stop();
    this.opts.onFatal(err);
  }

  /** Hidden: the host stops ticking (rAF stops by itself). Visible: it restarts its clock without
   *  catch-up and flags the next snapshot RESYNC, so the first frame back snaps. */
  private readonly onVisibility = (): void => {
    this.host.setHidden(document.hidden);
    // The time spent hidden is not a frame interval.
    if (!document.hidden) this.lastNow = performance.now();
  };

  private readonly frame = (now: number): void => {
    if (!this.running) return;
    this.raf = requestAnimationFrame(this.frame);
    const t0 = performance.now();
    const pair = this.pair;
    const host = this.host;
    const source = host.source;
    try {
      host.beforeFrame(t0);
    } catch (err) {
      const e = err instanceof Error ? err : new Error(String(err));
      this.fatal({ kind: 'worker', message: e.message, stack: e.stack });
      return;
    }
    if (!source.acquire(t0, pair)) return;
    if (!this.contractChecked) {
      try {
        pair.curr.assertContract();
      } catch (err) {
        this.fatal({ kind: 'contract', message: (err as Error).message });
        return;
      }
      this.contractChecked = true;
    }
    const renderer = this.renderer;
    const sv = pair.curr.staticVersion;
    if (sv !== this.lastStatic) {
      this.ctx.static = this.host.staticOf(sv);
      renderer.applyStatic(this.ctx.static);
      this.lastStatic = sv;
    }
    const t1 = performance.now();

    const ctx = this.ctx;
    // The rAF timestamp is the frame's start: it can precede a `lastNow` read with performance.now().
    ctx.frameMs = Math.max(0, now - this.lastNow);
    ctx.nowMs = now;
    this.lastNow = now;
    this.opts.onFrame(ctx);
    host.afterFrame();

    const t2 = performance.now();
    if (this.opts.profile) {
      this.profiledDraw(t0, t1, t2);
    } else {
      renderer.draw(pair.prev, pair.curr, pair.alpha);
    }
    const t3 = performance.now();
    this.updatePerf(ctx.frameMs, t1 - t0, t3 - t2);
  };

  /** `draw` wrapped in the slot stability check, then the frame's marks (allocates: debug only). */
  private profiledDraw(t0: number, t1: number, t2: number): void {
    const { prev, curr, alpha } = this.pair;
    const prevSeq = prev.u32[FrameHeader.SEQ_BEGIN];
    const currSeq = curr.u32[FrameHeader.SEQ_BEGIN];
    this.renderer.draw(prev, curr, alpha);
    if (!stable(prev, prevSeq) || !stable(curr, currSeq)) this.perf.tornDraws++;
    const t3 = performance.now();
    performance.measure('frame:acquire', { start: t0, end: t1 });
    performance.measure('frame:app', { start: t1, end: t2 });
    performance.measure('frame:draw', { start: t2, end: t3 });
    performance.measure('frame:total', { start: t0, end: t3 });
  }

  private updatePerf(frameMs: number, acquireMs: number, drawMs: number): void {
    const p = this.perf;
    const ctrl = this.host.ctrl;
    const c = this.host.source.counters;
    this.frameStats.push(frameMs);
    if (++this.framesSincePct >= 30) {
      this.framesSincePct = 0;
      this.frameStats.percentiles(this.pct);
      p.frameP50 = this.pct[0] as number;
      p.frameP95 = this.pct[1] as number;
      p.fps = this.frameStats.fps();
    }
    p.acquireMs = acquireMs;
    p.drawMs = drawMs;
    p.tickUsAvg = Atomics.load(ctrl, CTRL.TICK_US_AVG);
    p.tickUsMax = Atomics.load(ctrl, CTRL.TICK_US_MAX);
    p.ticksDropped = Atomics.load(ctrl, CTRL.TICKS_DROPPED);
    p.snapsSkipped = Atomics.load(ctrl, CTRL.SNAPS_SKIPPED);
    p.torn = c.torn;
    p.stale = c.stale;
    p.eventsLost = c.lost;
    p.inputDropped = this.host.input.dropped;
  }
}

/** Both seq stamps still hold the value read before the draw. */
function stable(view: FrameView, seq: number | undefined): boolean {
  return view.u32[FrameHeader.SEQ_BEGIN] === seq && view.u32[view.u32.length - 1] === seq;
}

function tierFromQuery(): Tier | null {
  const t = new URLSearchParams(location.search).get('tier');
  return t === 'A' || t === 'B' || t === 'D' ? t : null;
}

export async function createEngine(opts: EngineOptions): Promise<Engine> {
  const tier = opts.tier ?? tierFromQuery() ?? detectTier();
  if (tier === 'A' && !(globalThis.crossOriginIsolated === true && typeof SharedArrayBuffer === 'function')) {
    const message = 'Tier A needs a cross-origin isolated page (SharedArrayBuffer); use ?tier=B or ?tier=D.';
    opts.onFatal({ kind: 'unsupported', message });
    throw new Error(message);
  }

  let engine: EngineImpl | null = null;
  // A worker can fail while the renderer is still starting: kept until there is an engine to stop.
  let early: EngineFatal | null = null;
  const onWorkerFatal = (message: string, stack: string): void => {
    const err: EngineFatal = { kind: 'worker', message, stack };
    if (engine) engine.fatal(err);
    else early = err;
  };
  // The sim (worker, wasm, world) and the renderer (its chunk, then `init`) start side by side:
  // neither needs the other, and on a slow link each is mostly waiting.
  const [hosted, rendered] = await Promise.allSettled([
    startHost(tier, opts, onWorkerFatal),
    Promise.resolve(opts.renderer).then(async (renderer) => {
      await renderer.init(opts.canvas, opts.rendererOptions);
      return renderer;
    }),
  ]);
  if (hosted.status === 'rejected') {
    if (rendered.status === 'fulfilled') rendered.value.dispose();
    throw hosted.reason;
  }
  const host = hosted.value;
  if (rendered.status === 'rejected') {
    host.dispose();
    throw rendered.reason;
  }
  const renderer = rendered.value;
  const refuse = (): void => {
    host.dispose();
    renderer.dispose();
  };
  const c = host.contract;
  if (c.version !== RENDER_CONTRACT_VERSION || c.lo !== FINGERPRINT_LO >>> 0 || c.hi !== FINGERPRINT_HI >>> 0) {
    refuse();
    const err = new ContractMismatch(c);
    opts.onFatal({ kind: 'contract', message: err.message });
    throw err;
  }
  try {
    for (const v of host.views) v.assertContract();
  } catch (err) {
    refuse();
    opts.onFatal({ kind: 'contract', message: (err as Error).message });
    throw err;
  }

  engine = new EngineImpl(tier, host, opts, renderer);
  if (early) {
    refuse();
    opts.onFatal(early);
    throw new Error((early as EngineFatal).message);
  }
  renderer.onDeviceLost?.(() => engine?.fatal({ kind: 'renderer', message: 'GPU device lost' }));
  return engine;
}

function startHost(tier: Tier, opts: EngineOptions, onFatal: FatalFn): Promise<SimHost> {
  if (tier === 'A') return TierAHost.start(opts.sim, onFatal, opts.onNet);
  if (tier === 'B') return TierBHost.start(opts.sim, onFatal, opts.onNet);
  return InlineHost.create(opts.sim, opts.onNet);
}
