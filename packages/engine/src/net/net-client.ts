// The WebSocket side of the online sim (server spec §5.10.6), next to the wasm `NetSim` in the sim
// worker (tiers A/B) or on the main thread (tier D). Messages go straight into the wasm inbox;
// after each `advance` the outbox is flushed.
import type { NetSimHandle } from '@repo/sim-wasm';

import { NetState, emptyNetStats, netStatsView, readNetStats, type NetConfig, type NetListener } from './net-types';

/** Inputs are skipped while this much is still buffered (input redundancy covers the gap). */
const MAX_BUFFERED = 16 * 1024;
const INFO_EVERY_MS = 250;
/** Cached outbox views; cleared when full. Steady play sends a handful of (offset, length) pairs. */
const MAX_OUT_VIEWS = 64;

export interface NetClientOptions extends NetConfig {
  fingerprintLo: number;
  fingerprintHi: number;
  onInfo: NetListener;
}

export class NetClient {
  private ws: WebSocket | null = null;
  /** The wasm memory the views below were made over (a new object after the memory grows). */
  private buffer: ArrayBufferLike | null = null;
  private inbox!: Uint8Array;
  private bytes!: Uint8Array;
  private statsView!: DataView;
  /** One view per outbox message position and length, so a send allocates nothing. */
  private readonly outViews = new Map<number, Uint8Array>();
  private outPtr = 0;
  private readonly stats = emptyNetStats();
  private lastState = -1;
  private lastInfoMs = 0;
  private wsClose = 0;
  private url: string;
  private ticket: Uint8Array;

  constructor(
    private readonly sim: NetSimHandle,
    private readonly memory: WebAssembly.Memory,
    private readonly opts: NetClientOptions,
  ) {
    this.url = opts.url;
    this.ticket = opts.ticket;
  }

  /** A new socket and ticket for the same session: `Hello` carries `resume_tick`, so the room
   *  relays from the confirmed tick (or sends full state); the predicted world is kept. */
  reconnect(url: string, ticket: Uint8Array): void {
    const old = this.ws;
    this.ws = null;
    if (old) {
      old.onopen = old.onmessage = old.onclose = null;
      if (old.readyState <= WebSocket.OPEN) old.close(1000);
    }
    this.url = url;
    this.ticket = ticket;
    this.wsClose = 0;
    this.connect();
  }

  connect(): void {
    const ws = (this.ws = new WebSocket(this.url));
    ws.binaryType = 'arraybuffer';
    ws.onopen = (): void => {
      const t = this.ticket;
      if (t.length > this.sim.net_inbox_cap()) return this.close(1009);
      this.refreshViews();
      this.inbox.set(t);
      this.sim.net_hello(t.length, this.opts.fingerprintLo, this.opts.fingerprintHi, performance.now());
      this.flush(true);
      this.report(performance.now(), true);
    };
    ws.onmessage = (ev: MessageEvent<ArrayBuffer>): void => {
      if (this.ws !== ws) return;
      if (!(ev.data instanceof ArrayBuffer)) return this.close(1003);
      // The one allocation of ours per message: the socket hands over a fresh ArrayBuffer, and only
      // a view of it can be copied into wasm memory.
      const src = new Uint8Array(ev.data);
      if (src.length > this.sim.net_inbox_cap()) return this.close(1009);
      this.refreshViews();
      this.inbox.set(src);
      const now = performance.now();
      this.sim.net_on_message(src.length, now);
      // Pongs, resync requests, acks queued while handling the message.
      this.flush(true);
      this.report(now, false);
    };
    ws.onclose = (ev: CloseEvent): void => {
      if (this.ws !== ws) return;
      this.wsClose = ev.code || 1006;
      this.ws = null;
      this.report(performance.now(), true);
    };
  }

  /** The session's next tick deadline (ms, the `performance.now` clock); 0 while not running. */
  nextWakeupMs(): number {
    return this.sim.net_next_wakeup_ms();
  }

  /** `net_advance` + flush. Returns the ticks stepped. */
  advance(nowMs: number): number {
    const n = this.sim.net_advance(nowMs);
    this.flush(false);
    this.report(nowMs, false);
    return n;
  }

  close(code = 1000): void {
    const ws = this.ws;
    this.ws = null;
    if (ws && ws.readyState <= WebSocket.OPEN) ws.close(code);
    this.wsClose = code;
    this.report(performance.now(), true);
  }

  /** Rebuilds the views when wasm memory grew. The inbox and stats blocks never move otherwise. */
  private refreshViews(): void {
    const buf = this.memory.buffer;
    if (buf === this.buffer) return;
    this.buffer = buf;
    this.inbox = new Uint8Array(buf, this.sim.net_inbox_ptr(), this.sim.net_inbox_cap());
    this.statsView = netStatsView(buf, this.sim.net_stats_ptr());
    this.bytes = new Uint8Array(buf);
    this.outViews.clear();
  }

  /** The `len` outbox bytes at `at`. `send` copies them before it returns, so the view is reused. */
  private outView(at: number, len: number): Uint8Array {
    // Both fit 16 bits: the outbox is a few KB and a message length is a u16.
    const key = at * 0x10000 + len;
    let view = this.outViews.get(key);
    if (!view) {
      if (this.outViews.size >= MAX_OUT_VIEWS) this.outViews.clear();
      view = this.bytes.subarray(this.outPtr + at, this.outPtr + at + len);
      this.outViews.set(key, view);
    }
    return view;
  }

  /** Sends the queued `[len u16][msg]…` and clears the outbox. */
  private flush(force: boolean): void {
    const ws = this.ws;
    const len = this.sim.net_outbox_len();
    if (len === 0) return;
    if (!ws || ws.readyState !== WebSocket.OPEN || (!force && ws.bufferedAmount > MAX_BUFFERED)) {
      this.sim.net_outbox_clear();
      return;
    }
    this.refreshViews();
    const ptr = this.sim.net_outbox_ptr();
    if (ptr !== this.outPtr) {
      this.outPtr = ptr;
      this.outViews.clear();
    }
    const bytes = this.bytes;
    let at = 0;
    while (at + 2 <= len) {
      const n = (bytes[ptr + at] as number) | ((bytes[ptr + at + 1] as number) << 8);
      if (at + 2 + n > len) break;
      ws.send(this.outView(at + 2, n) as Uint8Array<ArrayBuffer>);
      at += 2 + n;
    }
    this.sim.net_outbox_clear();
  }

  private report(nowMs: number, force: boolean): void {
    const state = this.sim.net_state();
    if (!force && state === this.lastState && nowMs - this.lastInfoMs < INFO_EVERY_MS) return;
    this.lastState = state;
    this.lastInfoMs = nowMs;
    this.refreshViews();
    readNetStats(this.statsView, this.stats);
    const closed = this.wsClose !== 0 ? NetState.Closed : (state as NetState);
    this.opts.onInfo({ state: closed, wsClose: this.wsClose, stats: { ...this.stats } });
  }
}
