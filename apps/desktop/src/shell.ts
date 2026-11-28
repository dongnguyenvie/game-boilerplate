// The Tauri adapter for @repo/platform. Registered ahead of the game's entry (vite.config.ts,
// scripts/build-frontend.mjs), so the game's `detect()` returns it inside the shell.
import { LazyStore } from '@tauri-apps/plugin-store';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  createWebPlatform,
  registerPlatform,
  type PlatformLifecycle,
  type PlatformStorage,
  type Unlisten,
} from '@repo/platform';

/** What could not be written to the store: kept for this run, as a browser that refuses site data. */
function tauriStorage(): PlatformStorage {
  const store = new LazyStore('platform.json');
  const session = new Map<string, string>();

  return {
    async get(key) {
      if (session.has(key)) return session.get(key) ?? null;
      return (await store.get<string>(key).catch(() => null)) ?? null;
    },
    async set(key, value) {
      session.delete(key);
      try {
        await store.set(key, value);
        await store.save();
      } catch {
        session.set(key, value);
      }
    },
    async remove(key) {
      session.delete(key);
      // Nothing to remove, or no store: either way the key is gone for this run.
      await store.delete(key).catch(() => false);
      await store.save().catch(() => {});
    },
  };
}

/** Runs `subscribe` and returns its unlisten at once; the Tauri APIs hand it over asynchronously. */
function watching(subscribe: () => Promise<Unlisten>): Unlisten {
  let unlisten: Unlisten | undefined;
  let gone = false;
  subscribe().then(
    (off) => (gone ? off() : (unlisten = off)),
    () => {},
  );
  return () => {
    gone = true;
    unlisten?.();
  };
}

/** One shared state, so every listener sees the same changes; Tauri's listeners are added once. */
interface Watch {
  visible(): boolean;
  onChange(listener: () => void): Unlisten;
}

function windowWatch(web: PlatformLifecycle): Watch {
  let focused = true;
  let closing = false;
  const listeners = new Set<() => void>();
  let off: Unlisten | undefined;
  const visible = (): boolean => focused && !closing && web.isVisible();
  const update = (): void => {
    for (const listener of listeners) listener();
  };

  return {
    visible,
    onChange(listener) {
      listeners.add(listener);
      off ??= (() => {
        const offWeb = web.onVisibilityChange(update);
        const offFocus = watching(() =>
          getCurrentWindow().onFocusChanged((event) => {
            focused = event.payload;
            update();
          }),
        );
        const offClose = watching(() =>
          getCurrentWindow().onCloseRequested(() => {
            closing = true;
            update();
          }),
        );
        return () => {
          offWeb();
          offFocus();
          offClose();
        };
      })();
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          off?.();
          off = undefined;
        }
      };
    },
  };
}

/**
 * The web signals (the webview hides its page when its window is minimized) and the window's own: a
 * window that lost focus, or is being closed, is not visible, and pauses the game.
 */
function tauriLifecycle(web: PlatformLifecycle): PlatformLifecycle {
  const watch = windowWatch(web);

  /** Calls `listener` when paused changes; the state at the time is not reported. */
  const onPaused = (listener: (paused: boolean) => void): Unlisten => {
    let paused = !watch.visible();
    return watch.onChange(() => {
      const next = !watch.visible();
      if (next === paused) return;
      paused = next;
      listener(next);
    });
  };

  return {
    isVisible: watch.visible,
    onVisibilityChange: (listener) => watch.onChange(() => listener(watch.visible())),
    onPause: (listener) =>
      onPaused((paused) => {
        if (paused) listener();
      }),
    onResume: (listener) =>
      onPaused((paused) => {
        if (!paused) listener();
      }),
  };
}

registerPlatform({
  id: 'tauri',
  isSupported: () => '__TAURI_INTERNALS__' in globalThis,
  create: () => {
    const web = createWebPlatform();
    return { ...web, id: 'tauri', storage: tauriStorage(), lifecycle: tauriLifecycle(web.lifecycle) };
  },
});
