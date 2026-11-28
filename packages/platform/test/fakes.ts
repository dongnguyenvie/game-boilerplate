// Just enough of a browser for the web platform, in plain objects.
import type { WebEnv } from '../src/web/web-platform';

export class FakeStorage {
  readonly items = new Map<string, string>();
  readonly failing = new Set<'getItem' | 'setItem' | 'removeItem'>();

  private guard(op: 'getItem' | 'setItem' | 'removeItem'): void {
    if (this.failing.has(op)) throw new Error(`${op} refused`);
  }

  getItem(key: string): string | null {
    this.guard('getItem');
    return this.items.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.guard('setItem');
    this.items.set(key, value);
  }

  removeItem(key: string): void {
    this.guard('removeItem');
    this.items.delete(key);
  }
}

export interface FakeOptions {
  userAgent?: string;
  maxTouchPoints?: number;
  vibrate?: (pattern: number | number[]) => boolean;
  orientation?: object;
}

export function fakeEnv(options: FakeOptions = {}) {
  const storage = new FakeStorage();
  const win = new EventTarget();
  const doc = new EventTarget();
  const media = { coarse: false };
  const padding = { paddingTop: '', paddingRight: '', paddingBottom: '', paddingLeft: '' };
  const probes: { style: { cssText: string }; attached: boolean }[] = [];
  const document = Object.assign(doc, {
    visibilityState: 'visible',
    createElement: () => {
      const probe = {
        style: { cssText: '' },
        attached: false,
        remove: () => {
          probe.attached = false;
        },
      };
      probes.push(probe);
      return probe;
    },
    documentElement: {
      append: (probe: { attached: boolean }) => {
        probe.attached = true;
      },
    },
  });
  const window = Object.assign(win, {
    matchMedia: (query: string) => ({ matches: query === '(pointer: coarse)' && media.coarse }),
    getComputedStyle: () => padding,
  });
  const navigator = {
    userAgent: options.userAgent ?? '',
    maxTouchPoints: options.maxTouchPoints ?? 0,
    ...(options.vibrate ? { vibrate: options.vibrate } : {}),
  };
  const env = {
    window,
    document,
    navigator,
    screen: options.orientation ? { orientation: options.orientation } : undefined,
    localStorage: () => storage,
  } as unknown as WebEnv;
  /** The tab is hidden or shown. */
  const show = (visible: boolean): void => {
    document.visibilityState = visible ? 'visible' : 'hidden';
    document.dispatchEvent(new Event('visibilitychange'));
  };
  const pageEvent = (type: 'pagehide' | 'pageshow'): void => {
    window.dispatchEvent(new Event(type));
  };
  return { env, storage, media, padding, probes, show, pageEvent };
}
