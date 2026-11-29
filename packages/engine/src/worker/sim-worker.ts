// Worker entry (§8.4): owns the wasm sim and ticks it on a fixed step. Tier A publishes snapshots
// through the SAB slot ring; tier B posts pooled, transferred frame buffers.
import { computePoolLayout } from '../shared/pool-layout';
import type { FromWorker, ToWorker } from '../shared/protocol';
import { RingPipeline } from '../shared/ring-pipeline';
import { WorkerFlag, computeSabLayout } from '../shared/sab-layout';
import { SimRunner } from '../shared/sim-runner';
import { TickLoop } from '../shared/tick-loop';
import { PoolPipeline } from './pool-pipeline';

// The package's tsconfig has the DOM lib; this is the slice of DedicatedWorkerGlobalScope used here.
interface WorkerScope {
  postMessage(msg: FromWorker, transfer?: Transferable[]): void;
  onmessage: ((e: MessageEvent<ToWorker>) => void) | null;
}
const scope = globalThis as unknown as WorkerScope;

/** setTimeout scheduling around a TickLoop; the same for both tiers. */
class Scheduler {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;
  private readonly onTimer = (): void => this.wake();

  constructor(
    readonly loop: TickLoop,
    private readonly onFlags: (flags: number) => void,
  ) {}

  start(): void {
    this.loop.start(performance.now());
    this.onFlags(WorkerFlag.Running);
    this.schedule();
  }

  setHidden(hidden: boolean): void {
    if (this.stopped || hidden === this.loop.paused) return;
    if (hidden) {
      this.loop.pause();
      this.cancel();
      this.onFlags(WorkerFlag.Paused);
      return;
    }
    this.loop.resume(performance.now());
    this.onFlags(WorkerFlag.Running);
    this.schedule();
  }

  stop(): void {
    this.stopped = true;
    this.cancel();
    this.onFlags(0);
  }

  fatal(): void {
    this.stop();
    this.onFlags(WorkerFlag.Fatal);
  }

  private cancel(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  private schedule(): void {
    if (this.stopped || this.loop.paused) return;
    const wait = this.loop.nextWakeMs() - performance.now() - 1;
    this.timer = setTimeout(this.onTimer, wait > 0 ? wait : 0);
  }

  private wake(): void {
    this.timer = null;
    try {
      this.loop.runDue(performance.now());
    } catch (err) {
      this.fatal();
      postFatal(err);
      return;
    }
    this.schedule();
  }
}

function postFatal(err: unknown): void {
  const e = err instanceof Error ? err : new Error(String(err));
  scope.postMessage({ t: 'fatal', message: e.message, stack: e.stack ?? '' });
}

let sched: Scheduler | null = null;
let pool: PoolPipeline | null = null;
let simRunner: SimRunner | null = null;

async function init(msg: Extract<ToWorker, { t: 'init' }>): Promise<void> {
  const runner = await SimRunner.create(msg, (info) => scope.postMessage({ t: 'net', info }));
  simRunner = runner;
  const m = runner.module;
  const contract = { version: m.contractVersion(), lo: m.fingerprintLo(), hi: m.fingerprintHi() };
  const layout = computeSabLayout(runner.slotBytes, runner.staticBytes);

  if (msg.tier === 'A') {
    const sab = new SharedArrayBuffer(layout.totalBytes);
    const ring = new RingPipeline(runner, sab, layout, msg.tickHz);
    sched = new Scheduler(new TickLoop(msg.tickHz, ring), (f) => ring.setFlags(f));
    scope.postMessage({
      t: 'ready',
      timeOrigin: performance.timeOrigin,
      sab,
      layout,
      staticBuf: null,
      contract,
      slotBytes: runner.slotBytes,
    });
  } else {
    const staticBuf = new ArrayBuffer(runner.staticBytes);
    new Uint8Array(staticBuf).set(runner.staticBytesView());
    const p = (pool = new PoolPipeline(runner, computePoolLayout(runner.slotBytes), (msg, transfer) =>
      scope.postMessage(msg, transfer),
    ));
    sched = new Scheduler(new TickLoop(msg.tickHz, p), () => {});
    scope.postMessage(
      {
        t: 'ready',
        timeOrigin: performance.timeOrigin,
        sab: null,
        layout,
        staticBuf,
        contract,
        slotBytes: runner.slotBytes,
      },
      [staticBuf],
    );
    // Tick 0, so main has a frame (and a contract check) before the first scheduled tick.
    p.publishInitial();
  }
  sched.start();
}

scope.onmessage = (e: MessageEvent<ToWorker>): void => {
  const msg = e.data;
  switch (msg.t) {
    case 'init':
      init(msg).catch((err: unknown) => {
        sched?.fatal();
        postFatal(err);
      });
      break;
    case 'visibility':
      sched?.setHidden(msg.hidden);
      break;
    case 'net-reconnect':
      simRunner?.netReconnect(msg.url, msg.ticket);
      break;
    case 'input':
      pool?.pushInput(msg.words, msg.count, msg.cam);
      break;
    case 'return':
      pool?.giveBack(msg.buf);
      break;
    case 'net-debug': {
      const reply = simRunner?.netDebug(msg.op) ?? null;
      const state = reply !== null && typeof reply === 'object' ? [reply.state.buffer] : [];
      scope.postMessage({ t: 'net-debug', id: msg.id, reply } satisfies FromWorker, state);
      break;
    }
    case 'stop':
      sched?.stop();
      break;
  }
};
