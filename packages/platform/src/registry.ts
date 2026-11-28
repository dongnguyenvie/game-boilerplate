// Picks the implementation at runtime. Shells add theirs with `registerPlatform` before the game calls `detect()`.
import type { Platform } from './platform';
import { createWebPlatform } from './web/web-platform';

export interface PlatformAdapter {
  /** Unique, e.g. `tauri` or `capacitor`. */
  readonly id: string;
  /** Cheap and synchronous: whether the code runs inside this adapter's shell. */
  isSupported(): boolean;
  /** Called at most once. Load plugins lazily inside the (async) methods. */
  create(): Platform;
}

export interface PlatformRegistry {
  /**
   * Adds an adapter. The one registered last is asked first; the same id replaces the earlier one. Throws after
   * `detect()`: the game already holds a platform, so the adapter would be ignored.
   */
  registerPlatform(adapter: PlatformAdapter): void;
  /** The first supported adapter's platform, else the web one. Every call returns the same object. */
  detect(): Platform;
}

export interface RegistryState {
  adapters: PlatformAdapter[];
  platform: Platform | null;
}

export function createRegistry(
  fallback: () => Platform = createWebPlatform,
  state: RegistryState = { adapters: [], platform: null },
): PlatformRegistry {
  return {
    registerPlatform(adapter) {
      if (state.platform) {
        throw new Error(`registerPlatform("${adapter.id}") after detect(): register before the game starts`);
      }
      state.adapters = [adapter, ...state.adapters.filter((a) => a.id !== adapter.id)];
    },
    detect() {
      state.platform ??= state.adapters.find((a) => a.isSupported())?.create() ?? fallback();
      return state.platform;
    },
  };
}
