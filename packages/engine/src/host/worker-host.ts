// Main side of tiers A and B: starts the sim worker and waits for `ready` (B: and the first frame).
// A shares a SharedArrayBuffer with the worker; B exchanges transferred frame buffers and messages.
import { Command, FrameView, StaticView } from '@repo/contract';

import { SimClock } from '../clock/sim-clock';
import { PoolSource } from '../frame/pool-source';
import { RingSource } from '../frame/ring-source';
import { InputRingWriter } from '../shared/input-ring';
import { INPUT_BATCH_CAP, computePoolLayout } from '../shared/pool-layout';
import type { ContractInfo, FromWorker, ToWorker } from '../shared/protocol';
import { CONTROL_BYTES, controlView, writeCullRect, type SabLayout } from '../shared/sab-layout';
import type { NetDebugOp, NetDebugReply, NetListener } from '../net/net-types';
import type { SimConfig } from '../shared/sim-runner';
import type { InputSink, SimHost } from './sim-host';

type Ready = Extract<FromWorker, { t: 'ready' }>;
export type FatalFn = (message: string, stack: string) => void;

interface WorkerSide {
  onMessage(m: FromWorker): void;
}

/** Agent debug calls to the worker (`net-debug`), matched to their replies by id. */
class NetDebugCalls {
  private next = 0;
  private readonly pending = new Map<number, (r: NetDebugReply) => void>();

  constructor(private readonly worker: Worker) {}

  call(op: NetDebugOp): Promise<NetDebugReply> {
    const id = ++this.next;
    return new Promise((resolve) => {
      this.pending.set(id, resolve);
      this.worker.postMessage({ t: 'net-debug', id, op } satisfies ToWorker);
    });
  }

  settle(id: number, reply: NetDebugReply): void {
    this.pending.get(id)?.(reply);
    this.pending.delete(id);
  }
}

/** Spawns the worker, builds the host on `ready`, then forwards every later message to it. */
function startWorker<H extends WorkerSide>(
  tier: 'A' | 'B',
  sim: SimConfig,
  build: (worker: Worker, ready: Ready, calls: NetDebugCalls) => H,
  onFatal: FatalFn,
  onNet?: NetListener,
): Promise<H> {
  const worker = new Worker(new URL('../worker/sim-worker.ts', import.meta.url), { type: 'module' });
  return new Promise<H>((resolve, reject) => {
    let host: H | null = null;
    const calls = new NetDebugCalls(worker);
    worker.onmessage = (e: MessageEvent<FromWorker>): void => {
      const m = e.data;
      if (m.t === 'net') {
        onNet?.(m.info);
      } else if (m.t === 'net-debug') {
        calls.settle(m.id, m.reply);
      } else if (m.t === 'fatal') {
        if (host) onFatal(m.message, m.stack);
        else reject(Object.assign(new Error(m.message), { stack: m.stack }));
      } else if (host) {
        host.onMessage(m);
      } else if (m.t === 'ready') {
        try {
          host = build(worker, m, calls);
          resolve(host);
        } catch (err) {
          worker.terminate();
          reject(err instanceof Error ? err : new Error(String(err)));
        }
      }
    };
    worker.onerror = (e: ErrorEvent): void => {
      e.preventDefault();
      const msg = e.message || 'sim worker failed to load';
      if (host) onFatal(msg, '');
      else reject(new Error(msg));
    };
    const init: ToWorker = { t: 'init', tier, ...sim };
    worker.postMessage(init);
  });
}

/** Tier A: SharedArrayBuffer slot ring, input/event rings and the epoch seqlock. */
export class TierAHost implements SimHost, WorkerSide {
  readonly source: RingSource;
  readonly input: InputRingWriter;
  readonly contract: ContractInfo;
  readonly ctrl: Int32Array;
  readonly views: readonly FrameView[];
  private readonly ctrlF32: Float32Array;
  private readonly sab: SharedArrayBuffer;
  private readonly layout: SabLayout;
  private staticView: StaticView | null = null;
  private staticVersion = -1;

  private constructor(
    private readonly worker: Worker,
    ready: Ready,
    tickHz: number,
    private readonly calls: NetDebugCalls,
  ) {
    if (!ready.sab) throw new Error('tier A worker sent no SharedArrayBuffer');
    this.sab = ready.sab;
    this.layout = ready.layout;
    this.contract = ready.contract;
    this.ctrl = controlView(this.sab);
    this.ctrlF32 = new Float32Array(this.sab, 0, this.ctrl.length);
    const clock = new SimClock(performance.timeOrigin - ready.timeOrigin, tickHz);
    this.source = new RingSource(this.sab, this.layout, clock);
    this.views = this.source.reader.views;
    this.input = new InputRingWriter(this.sab, this.layout);
  }

  static start(sim: SimConfig, onFatal: FatalFn, onNet?: NetListener): Promise<TierAHost> {
    return startWorker('A', sim, (w, ready, calls) => new TierAHost(w, ready, sim.tickHz, calls), onFatal, onNet);
  }

  onMessage(): void {}

  /** The static region; a new view only when its version changes. */
  staticOf(version: number): StaticView {
    if (!this.staticView || version !== this.staticVersion) {
      this.staticView = new StaticView(this.sab, this.layout.staticOffset, this.layout.staticBytes);
      this.staticVersion = version;
    }
    return this.staticView;
  }

  setCullRect(cx: number, cy: number, halfW: number, halfH: number): void {
    writeCullRect(this.ctrl, this.ctrlF32, cx, cy, halfW, halfH);
  }

  setHidden(hidden: boolean): void {
    this.worker.postMessage({ t: 'visibility', hidden } satisfies ToWorker);
  }

  beforeFrame(): void {}

  afterFrame(): void {}

  netReconnect(url: string, ticket: Uint8Array): void {
    this.worker.postMessage({ t: 'net-reconnect', url, ticket } satisfies ToWorker);
  }

  netDebug(op: NetDebugOp): Promise<NetDebugReply> {
    return this.calls.call(op);
  }

  dispose(): void {
    this.worker.postMessage({ t: 'stop' } satisfies ToWorker);
    this.source.dispose();
    this.worker.terminate();
  }
}

/**
 * Tier B commands: batched per frame (cap 64) and posted with the cull rect in one `input` message,
 * only when there is a command or the rect moved. The message object and arrays are reused; the
 * structured clone copies them (one clone per message: the accepted exception of §0.2).
 */
class InputBatcher implements InputSink {
  private readonly msg: Extract<ToWorker, { t: 'input' }>;
  private readonly words = new Uint32Array(INPUT_BATCH_CAP * Command.WORDS);
  private readonly cam = new Float32Array(4);
  private count = 0;
  private camDirty = false;
  private _dropped = 0;

  constructor() {
    this.msg = { t: 'input', words: this.words, count: 0, cam: this.cam };
  }

  get dropped(): number {
    return this._dropped;
  }

  push(src: Uint32Array, at: number): boolean {
    if (this.count >= INPUT_BATCH_CAP) {
      this._dropped++;
      return false;
    }
    const o = this.count * Command.WORDS;
    for (let i = 0; i < Command.WORDS; i++) this.words[o + i] = src[at + i] as number;
    this.count++;
    return true;
  }

  setCam(cx: number, cy: number, halfW: number, halfH: number): void {
    const c = this.cam;
    // Compare as stored f32, so an unchanged rect does not count as a move.
    if (
      c[0] === Math.fround(cx) &&
      c[1] === Math.fround(cy) &&
      c[2] === Math.fround(halfW) &&
      c[3] === Math.fround(halfH)
    ) {
      return;
    }
    c[0] = cx;
    c[1] = cy;
    c[2] = halfW;
    c[3] = halfH;
    this.camDirty = true;
  }

  flush(worker: Worker): void {
    if (this.count === 0 && !this.camDirty) return;
    this.msg.count = this.count;
    worker.postMessage(this.msg);
    this.count = 0;
    this.camDirty = false;
  }
}

/** Tier B: no SharedArrayBuffer (page not cross-origin isolated). */
export class TierBHost implements SimHost, WorkerSide {
  readonly source: PoolSource;
  readonly input: InputBatcher;
  readonly contract: ContractInfo;
  /** Telemetry mirror at CTRL indices, written from each frame. */
  readonly ctrl = new Int32Array(CONTROL_BYTES >>> 2);
  views: readonly FrameView[] = [];
  private readonly clock: SimClock;
  private readonly staticView: StaticView;
  private readonly returnMsg: Extract<ToWorker, { t: 'return' }> = { t: 'return', buf: new ArrayBuffer(0) };
  private readonly transfer: Transferable[] = [];
  private firstFrame: (() => void) | null = null;
  private readonly giveBack = (buf: ArrayBuffer): void => {
    const m = this.returnMsg;
    m.buf = buf;
    this.transfer[0] = buf;
    this.worker.postMessage(m, this.transfer);
    this.transfer.length = 0;
  };

  private constructor(
    private readonly worker: Worker,
    ready: Ready,
    tickHz: number,
    private readonly calls: NetDebugCalls,
  ) {
    if (!ready.staticBuf) throw new Error('tier B worker sent no static buffer');
    this.contract = ready.contract;
    this.clock = new SimClock(performance.timeOrigin - ready.timeOrigin, tickHz);
    this.staticView = new StaticView(ready.staticBuf, 0, ready.staticBuf.byteLength);
    this.source = new PoolSource(computePoolLayout(ready.slotBytes), this.clock, this.ctrl, this.giveBack);
    this.input = new InputBatcher();
  }

  /** Resolves once the first frame (tick 0) is in, so the contract can be checked on a copy of it. */
  static async start(sim: SimConfig, onFatal: FatalFn, onNet?: NetListener): Promise<TierBHost> {
    const host = await startWorker(
      'B',
      sim,
      (w, ready, calls) => new TierBHost(w, ready, sim.tickHz, calls),
      onFatal,
      onNet,
    );
    await new Promise<void>((resolve) => {
      if (host.source.newest()) resolve();
      else host.firstFrame = resolve;
    });
    // A copy: the renderer may still be starting, and once POOL_HOLD_MAX newer frames are in, the pool
    // hands this buffer back to the worker, which detaches it (its words then read as undefined).
    const first = (host.source.newest() as FrameView).u32.slice();
    host.views = [new FrameView(first.buffer, 0, first.byteLength)];
    return host;
  }

  onMessage(m: FromWorker): void {
    if (m.t === 'frame') {
      this.source.receive(m.buf, m.tick, m.eventCount);
      if (this.firstFrame) {
        this.firstFrame();
        this.firstFrame = null;
      }
    } else if (m.t === 'epoch') {
      this.clock.setEpoch(m.epochMs, m.epochTick);
    }
  }

  /** Static is written once (one static_version in M3); the buffer came with `ready`. */
  staticOf(): StaticView {
    return this.staticView;
  }

  setCullRect(cx: number, cy: number, halfW: number, halfH: number): void {
    this.input.setCam(cx, cy, halfW, halfH);
  }

  setHidden(hidden: boolean): void {
    this.worker.postMessage({ t: 'visibility', hidden } satisfies ToWorker);
  }

  beforeFrame(): void {}

  afterFrame(): void {
    this.input.flush(this.worker);
  }

  netReconnect(url: string, ticket: Uint8Array): void {
    this.worker.postMessage({ t: 'net-reconnect', url, ticket } satisfies ToWorker);
  }

  netDebug(op: NetDebugOp): Promise<NetDebugReply> {
    return this.calls.call(op);
  }

  dispose(): void {
    this.worker.postMessage({ t: 'stop' } satisfies ToWorker);
    this.source.dispose();
    this.worker.terminate();
  }
}
