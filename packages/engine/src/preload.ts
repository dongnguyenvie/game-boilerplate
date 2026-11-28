import { loadSimWasm } from '@repo/sim-wasm';

/**
 * Fetches the sim wasm and its glue ahead of `createEngine`, for a page that waits before it boots (the online
 * lobby): the sim worker then reads both from the HTTP cache. A failure is left for the boot to report.
 */
export function preloadSim(): void {
  loadSimWasm().catch(() => {});
}
