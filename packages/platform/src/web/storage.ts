import type { PlatformStorage } from '../platform';

/**
 * `localStorage`, which can be missing or throw (private mode, blocked site data, full quota). What it refuses is
 * kept in memory and wins over the stored value until a later write succeeds.
 */
export function webStorage(open: () => Storage): PlatformStorage {
  /** null: removed, but `localStorage` may still hold the old value. */
  const unsaved = new Map<string, string | null>();
  const write = (key: string, value: string | null): Promise<void> => {
    try {
      if (value === null) open().removeItem(key);
      else open().setItem(key, value);
      unsaved.delete(key);
    } catch {
      unsaved.set(key, value);
    }
    return Promise.resolve();
  };
  return {
    get(key) {
      const kept = unsaved.get(key);
      if (kept !== undefined) return Promise.resolve(kept);
      try {
        return Promise.resolve(open().getItem(key));
      } catch {
        return Promise.resolve(null);
      }
    },
    set: (key, value) => write(key, value),
    remove: (key) => write(key, null),
  };
}
