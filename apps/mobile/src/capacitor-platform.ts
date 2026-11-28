// The Capacitor adapter of @repo/platform: the web platform with storage, lifecycle, haptics and orientation
// replaced by native plugins (docs/specs/multiplatform.md). `device` stays the web one: the pointer media query
// and `env(safe-area-inset-*)` work in both native web views. IAP and ads stay stubs.
import { App } from '@capacitor/app';
import { Capacitor } from '@capacitor/core';
import { Haptics } from '@capacitor/haptics';
import { Preferences } from '@capacitor/preferences';
import { ScreenOrientation } from '@capacitor/screen-orientation';
import { StatusBar } from '@capacitor/status-bar';
import {
  createWebPlatform,
  type Platform,
  type PlatformAdapter,
  type PlatformHaptics,
  type PlatformLifecycle,
  type PlatformOrientation,
  type PlatformStorage,
  type Unlisten,
} from '@repo/platform';

const warn =
  (what: string) =>
  (error: unknown): void =>
    console.warn(`capacitor: ${what} failed`, error);

/** Preferences (UserDefaults, SharedPreferences). What it refuses is kept in memory, as in the web storage. */
function preferencesStorage(): PlatformStorage {
  /** null: removed, but Preferences may still hold the old value. */
  const unsaved = new Map<string, string | null>();
  const write = async (key: string, value: string | null): Promise<void> => {
    try {
      if (value === null) await Preferences.remove({ key });
      else await Preferences.set({ key, value });
      unsaved.delete(key);
    } catch (error) {
      unsaved.set(key, value);
      warn('storage write')(error);
    }
  };
  return {
    async get(key) {
      const kept = unsaved.get(key);
      if (kept !== undefined) return kept;
      try {
        return (await Preferences.get({ key })).value;
      } catch (error) {
        warn('storage read')(error);
        return null;
      }
    },
    set: (key, value) => write(key, value),
    remove: (key) => write(key, null),
  };
}

/**
 * Paused while either the app (App plugin: background and foreground) or the page (the web signals) says so. The two
 * arrive in no fixed order, so listeners hear only changes of the combined state.
 */
function appLifecycle(web: PlatformLifecycle): PlatformLifecycle {
  let appPaused = false;
  let pagePaused = !web.isVisible();
  let visible = !pagePaused;
  const listeners = new Set<(visible: boolean) => void>();

  const update = (): void => {
    const next = !appPaused && !pagePaused;
    if (next === visible) return;
    visible = next;
    for (const listener of listeners) listener(next);
  };
  const setApp = (paused: boolean): void => {
    appPaused = paused;
    update();
  };
  const setPage = (paused: boolean): void => {
    pagePaused = paused;
    update();
  };

  web.onPause(() => setPage(true));
  web.onResume(() => setPage(false));
  App.addListener('pause', () => setApp(true)).catch(warn('pause listener'));
  App.addListener('resume', () => setApp(false)).catch(warn('resume listener'));

  const listen = (listener: (visible: boolean) => void): Unlisten => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };
  return {
    isVisible: () => visible,
    onVisibilityChange: (listener) => listen((v) => listener(v)),
    onPause: (listener) =>
      listen((v) => {
        if (!v) listener();
      }),
    onResume: (listener) =>
      listen((v) => {
        if (v) listener();
      }),
  };
}

/** The Haptics plugin vibrates once per call, so a pattern's "on" parts are timed here. */
function nativeHaptics(): PlatformHaptics {
  const timers: ReturnType<typeof setTimeout>[] = [];
  const pulse = (duration: number): void => {
    if (duration > 0) Haptics.vibrate({ duration }).catch(warn('vibrate'));
  };
  return {
    vibrate(pattern) {
      // As with navigator.vibrate, a new call replaces the pattern that is still running.
      for (const timer of timers) clearTimeout(timer);
      timers.length = 0;
      if (typeof pattern === 'number') {
        pulse(pattern);
        return;
      }
      let at = 0;
      pattern.forEach((duration, i) => {
        if (i % 2 === 0) {
          if (at === 0) pulse(duration);
          else timers.push(setTimeout(pulse, at, duration));
        }
        at += duration;
      });
    },
  };
}

function nativeOrientation(): PlatformOrientation {
  return {
    async lock(orientation) {
      try {
        await ScreenOrientation.lock({ orientation });
        return true;
      } catch (error) {
        warn('orientation lock')(error);
        return false;
      }
    },
    unlock() {
      ScreenOrientation.unlock().catch(warn('orientation unlock'));
    },
  };
}

function createCapacitorPlatform(): Platform {
  const web = createWebPlatform();
  // The game is full screen. Safe areas stay in force: the CSS reads env(safe-area-inset-*).
  StatusBar.hide().catch(warn('status bar hide'));
  return {
    ...web,
    id: 'capacitor',
    storage: preferencesStorage(),
    lifecycle: appLifecycle(web.lifecycle),
    haptics: nativeHaptics(),
    orientation: nativeOrientation(),
  };
}

export const capacitorAdapter: PlatformAdapter = {
  id: 'capacitor',
  isSupported: () => Capacitor.isNativePlatform(),
  create: createCapacitorPlatform,
};
