// The part of wasm-bindgen's output the engine uses. Hand-written so `pnpm check` type-checks on a
// fresh clone without a wasm build; `parity.ts` (gates:web, after build:wasm) checks it against pkg/.

/** One `Sim` in wasm memory. Pointers are byte addresses into `memory().buffer`. */
export interface SimHandle {
  input_ptr(): number;
  input_cap(): number;
  push_inputs(n: number): void;
  step(): void;
  write_snapshot(camX: number, camY: number, halfW: number, halfH: number, flags: number): void;
  snapshot_ptr(): number;
  snapshot_len(): number;
  static_ptr(): number;
  static_len(): number;
  static_version(): number;
  events_ptr(): number;
  event_count(): number;
  tick(): number;
  state_hash_lo(): number;
  state_hash_hi(): number;
  free(): void;
}

/** The online sim (`NetSim`, server spec §5.10.5): the `Sim` surface plus the `net_*` calls. */
export interface NetSimHandle extends SimHandle {
  net_inbox_ptr(): number;
  net_inbox_cap(): number;
  net_hello(len: number, fingerprintLo: number, fingerprintHi: number, nowMs: number): void;
  net_on_message(len: number, nowMs: number): number;
  net_advance(nowMs: number): number;
  net_outbox_ptr(): number;
  net_outbox_len(): number;
  net_outbox_clear(): void;
  net_next_wakeup_ms(): number;
  net_stats_ptr(): number;
  net_state(): number;
  net_slot(): number;
  /** Agent debug (docs/debug.md): desyncs seen; 0 = the `desync_*` calls are empty. */
  desync_count(): number;
  desync_tick(): number;
  /** Hex, 16 digits. */
  desync_client_hash(): string;
  desync_server_hash(): string;
  /** The client's state bytes after `desync_tick()` (a copy). */
  desync_state(): Uint8Array;
  /** Forces a desync: the next checked hash differs. False before the first state. */
  debug_nudge(): boolean;
}

export interface SimWasmModule {
  /** `seed` is a non-negative integer below 2^53; it is split into u32 halves. */
  createSim(seed: number, tickHz: number, decoCount: number, botMask: number): SimHandle;
  /** `maxPredict` caps the prediction window; 0 = the default (48). */
  createNetSim(maxPredict: number): NetSimHandle;
  netFingerprintLo(): number;
  netFingerprintHi(): number;
  memory(): WebAssembly.Memory;
  contractVersion(): number;
  fingerprintLo(): number;
  fingerprintHi(): number;
  /** Field-by-field difference of two saved states, one line per differing word. */
  stateDiff(a: Uint8Array, b: Uint8Array): string;
}

/** The raw wasm-bindgen module (`pkg/sim.js`) as `index.ts` uses it. */
export interface SimWasmRaw {
  default(input?: {
    module_or_path: string | URL | Request | Response | BufferSource | WebAssembly.Module;
  }): Promise<unknown>;
  Sim: new (seedLo: number, seedHi: number, tickHz: number, decoCount: number, botMask: number) => SimHandle;
  NetSim: {
    new (maxPredict: number): NetSimHandle;
    net_fingerprint_lo(): number;
    net_fingerprint_hi(): number;
  };
  wasm_memory(): unknown;
  contract_version(): number;
  contract_fingerprint_lo(): number;
  contract_fingerprint_hi(): number;
  state_diff(a: Uint8Array, b: Uint8Array): string;
}
