// Compile-time check that the generated pkg/ still provides everything `api.ts` declares. Only in
// tsconfig.parity.json (run by gates:web after build:wasm), never in the default tsconfig.
import * as raw from '../pkg/sim.js';
import type { SimWasmRaw } from './api';

export const parity: SimWasmRaw = raw;
