import type { PlatformHaptics } from '../platform';

export function webHaptics(nav: Navigator): PlatformHaptics {
  return {
    vibrate(pattern) {
      // Missing in Safari (and typed as always there).
      if (typeof nav.vibrate !== 'function') return;
      try {
        nav.vibrate(typeof pattern === 'number' ? pattern : [...pattern]);
      } catch {
        // Refused: haptics are never required.
      }
    },
  };
}
