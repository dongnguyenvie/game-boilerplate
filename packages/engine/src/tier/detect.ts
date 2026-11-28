export type Tier = 'A' | 'B' | 'D';

/** A when the page is cross-origin isolated (SharedArrayBuffer usable), else B. */
export function detectTier(): Tier {
  return globalThis.crossOriginIsolated === true && typeof SharedArrayBuffer === 'function' ? 'A' : 'B';
}
