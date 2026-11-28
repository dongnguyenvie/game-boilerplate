import type { OrientationKind, PlatformOrientation } from '../platform';

/** `lock` is missing from TypeScript's DOM types and from some browsers. */
type LockableOrientation = {
  lock?: (orientation: OrientationKind) => Promise<void>;
  unlock?: () => void;
};

export function webOrientation(screen: Screen | undefined): PlatformOrientation {
  const target = (): LockableOrientation | undefined => screen?.orientation as LockableOrientation | undefined;
  return {
    async lock(orientation) {
      const t = target();
      if (typeof t?.lock !== 'function') return false;
      try {
        await t.lock(orientation);
        return true;
      } catch {
        return false;
      }
    },
    unlock() {
      try {
        target()?.unlock?.();
      } catch {
        // Nothing was locked, or the browser has no lock.
      }
    },
  };
}
