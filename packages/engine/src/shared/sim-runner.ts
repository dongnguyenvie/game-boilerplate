// One tick of the worker pipeline over the wasm `Sim` (§8.4). Used by the worker (A/B) and the
// inline host (D).
import { C, Event } from '@repo/contract';
import { loadSimWasm, type NetSimHandle, type SimHandle, type SimWasmModule } from '@repo/sim-wasm';

import { NetClient } from '../net/net-client';
import type { NetConfig, NetDebugOp, NetDebugReply, NetListener } from '../net/net-types';

export interface SimConfig {
  seed: number;
  tickHz: 30 | 60;
  decoCount: number;
  botMask: number;
  /** Online (server spec §5.10): the sim is a predicted `NetSim` fed by a room over WebSocket. */
  net?: NetConfig;
}

export class SimRunner {
  readonly slotBytes: number;
  readonly staticBytes: number;
  readonly module: SimWasmModule;
  private readonly sim: SimHandle;
  private readonly memory: WebAssembly.Memory;
  private buffer: ArrayBuffer | SharedArrayBuffer | null = null;
  private input!: Uint32Array;
  private snap!: Uint8Array;
  private events!: Uint32Array;
  private statics!: Uint8Array;
  private readonly net: NetClient | null;
  /** Online only: `sim` as a `NetSim`. */
  private readonly netSim: NetSimHandle | null;

  private constructor(module: SimWasmModule, sim: SimHandle, net: NetClient | null, netSim: NetSimHandle | null) {
    this.module = module;
    this.sim = sim;
    this.net = net;
    this.netSim = netSim;
    this.memory = module.memory();
    this.slotBytes = sim.snapshot_len();
    this.staticBytes = sim.static_len();
    this.refreshViews();
  }

  /** `onNet` receives the online state and stats (unused offline). */
  static async create(cfg: SimConfig, onNet?: NetListener): Promise<SimRunner> {
    const module = await loadSimWasm();
    if (!cfg.net) {
      return new SimRunner(module, module.createSim(cfg.seed, cfg.tickHz, cfg.decoCount, cfg.botMask), null, null);
    }
    const sim = module.createNetSim(cfg.net.maxPredict ?? 0);
    const net = new NetClient(sim, module.memory(), {
      ...cfg.net,
      fingerprintLo: module.netFingerprintLo(),
      fingerprintHi: module.netFingerprintHi(),
      onInfo: onNet ?? ((): void => {}),
    });
    const runner = new SimRunner(module, sim, net, sim);
    net.connect();
    return runner;
  }

  /** Rebuilds the views when wasm memory grew (the buffer object changes identity). */
  private refreshViews(): void {
    const buf = this.memory.buffer;
    if (buf === this.buffer) return;
    this.buffer = buf;
    const s = this.sim;
    this.input = new Uint32Array(buf, s.input_ptr(), s.input_cap() * 4);
    this.snap = new Uint8Array(buf, s.snapshot_ptr(), this.slotBytes);
    this.events = new Uint32Array(buf, s.events_ptr(), C.EVENT_CAP * Event.WORDS);
    this.statics = new Uint8Array(buf, s.static_ptr(), this.staticBytes);
  }

  inputView(): Uint32Array {
    this.refreshViews();
    return this.input;
  }

  inputCap(): number {
    return this.sim.input_cap();
  }

  snapshotBytes(): Uint8Array {
    this.refreshViews();
    return this.snap;
  }

  eventsView(): Uint32Array {
    this.refreshViews();
    return this.events;
  }

  eventCount(): number {
    return this.sim.event_count();
  }

  staticBytesView(): Uint8Array {
    this.refreshViews();
    return this.statics;
  }

  staticVersion(): number {
    return this.sim.static_version();
  }

  /** push_inputs(n); step(); and when `snapshot`, write_snapshot(cam, flags). Returns the tick. */
  tick(nInputs: number, cam: Float32Array, flags: number, snapshot: boolean): number {
    const s = this.sim;
    if (nInputs > 0) s.push_inputs(nInputs);
    // Online: the session runs its own due ticks (prediction, rollback); the returned tick may
    // jump, and TickLoop re-epochs on a jump.
    if (this.net) this.net.advance(performance.now());
    else s.step();
    if (snapshot) s.write_snapshot(cam[0] as number, cam[1] as number, cam[2] as number, cam[3] as number, flags);
    return s.tick();
  }

  /** Online: the net session's next tick deadline (ms); 0 offline or while not running. */
  netWakeMs(): number {
    return this.net?.nextWakeupMs() ?? 0;
  }

  /** write_snapshot without a tick (the initial frame). */
  snapshot(cam: Float32Array, flags: number): void {
    this.sim.write_snapshot(cam[0] as number, cam[1] as number, cam[2] as number, cam[3] as number, flags);
  }

  /** Online: reconnect the same session (the room resumes it or sends full state). */
  netReconnect(url: string, ticket: Uint8Array): void {
    this.net?.reconnect(url, ticket);
  }

  /** Agent debug (docs/debug.md): the last desync dump, or a forced desync. Offline: null. */
  netDebug(op: NetDebugOp): NetDebugReply {
    const s = this.netSim;
    if (!s) return null;
    if (op === 'nudge') return s.debug_nudge();
    if (s.desync_count() === 0) return null;
    return {
      count: s.desync_count(),
      tick: s.desync_tick(),
      clientHash: s.desync_client_hash(),
      serverHash: s.desync_server_hash(),
      state: s.desync_state(),
    };
  }

  dispose(): void {
    this.net?.close();
    this.sim.free();
  }
}
