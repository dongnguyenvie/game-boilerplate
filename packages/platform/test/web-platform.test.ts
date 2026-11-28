import { describe, expect, it, vi } from 'vitest';

import { osOf } from '../src/web/device';
import { createWebPlatform } from '../src/web/web-platform';
import { fakeEnv } from './fakes';

describe('storage', () => {
  it('sets, gets and removes', async () => {
    const { env, storage } = fakeEnv();
    const s = createWebPlatform(env).storage;
    expect(await s.get('k')).toBeNull();
    await s.set('k', 'v');
    expect(storage.items.get('k')).toBe('v');
    expect(await s.get('k')).toBe('v');
    await s.remove('k');
    expect(await s.get('k')).toBeNull();
    expect(storage.items.has('k')).toBe(false);
  });

  it('keeps values in memory when localStorage itself is refused', async () => {
    const { env } = fakeEnv();
    env.localStorage = () => {
      throw new Error('SecurityError');
    };
    const s = createWebPlatform(env).storage;
    expect(await s.get('k')).toBeNull();
    await s.set('k', 'v');
    expect(await s.get('k')).toBe('v');
    await s.remove('k');
    expect(await s.get('k')).toBeNull();
  });

  it('prefers an unsaved value over the stale stored one, until a write succeeds', async () => {
    const { env, storage } = fakeEnv();
    const s = createWebPlatform(env).storage;
    await s.set('k', 'old');
    storage.failing.add('setItem');
    await s.set('k', 'new');
    expect(await s.get('k')).toBe('new');
    storage.failing.clear();
    await s.set('k', 'newer');
    storage.items.set('k', 'from another tab');
    expect(await s.get('k')).toBe('from another tab');
  });

  it('does not bring back a value whose removal failed', async () => {
    const { env, storage } = fakeEnv();
    const s = createWebPlatform(env).storage;
    await s.set('k', 'v');
    storage.failing.add('removeItem');
    await s.remove('k');
    expect(await s.get('k')).toBeNull();
  });
});

describe('lifecycle', () => {
  it('reports visibility changes until unlistened', () => {
    const { env, show } = fakeEnv();
    const { lifecycle } = createWebPlatform(env);
    const seen: boolean[] = [];
    const off = lifecycle.onVisibilityChange((v) => seen.push(v));
    expect(lifecycle.isVisible()).toBe(true);
    show(false);
    expect(lifecycle.isVisible()).toBe(false);
    show(true);
    off();
    off();
    show(false);
    expect(seen).toEqual([false, true]);
  });

  it('pauses and resumes once per change, from visibility or page events', () => {
    const { env, show, pageEvent } = fakeEnv();
    const { lifecycle } = createWebPlatform(env);
    const log: string[] = [];
    const offPause = lifecycle.onPause(() => log.push('pause'));
    const offResume = lifecycle.onResume(() => log.push('resume'));
    pageEvent('pageshow'); // the first load: nothing was paused
    show(false);
    pageEvent('pagehide');
    show(true);
    pageEvent('pagehide'); // leaving while still visible
    pageEvent('pageshow'); // back from the back/forward cache
    expect(log).toEqual(['pause', 'resume', 'pause', 'resume']);
    offPause();
    offResume();
    show(false);
    pageEvent('pagehide');
    show(true);
    expect(log).toHaveLength(4);
  });

  it('resumes a page that started hidden', () => {
    const { env, show } = fakeEnv();
    show(false);
    const resumed = vi.fn();
    createWebPlatform(env).lifecycle.onResume(resumed);
    show(true);
    expect(resumed).toHaveBeenCalledTimes(1);
  });
});

describe('haptics', () => {
  it('passes the pattern to navigator.vibrate', () => {
    const vibrate = vi.fn(() => true);
    const { haptics } = createWebPlatform(fakeEnv({ vibrate }).env);
    haptics.vibrate(10);
    haptics.vibrate([5, 20, 5]);
    expect(vibrate.mock.calls).toEqual([[10], [[5, 20, 5]]]);
  });

  it('does nothing where vibrate is missing or throws', () => {
    expect(() => createWebPlatform(fakeEnv().env).haptics.vibrate(10)).not.toThrow();
    const vibrate = (): boolean => {
      throw new Error('blocked');
    };
    expect(() => createWebPlatform(fakeEnv({ vibrate }).env).haptics.vibrate(10)).not.toThrow();
  });
});

describe('device', () => {
  it.each([
    ['Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)', 5, 'ios'],
    ['Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)', 5, 'ios'],
    ['Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)', 0, 'macos'],
    ['Mozilla/5.0 (Linux; Android 15; K)', 5, 'android'],
    ['Mozilla/5.0 (Windows NT 10.0; Win64; x64)', 10, 'windows'],
    ['Mozilla/5.0 (X11; Linux x86_64)', 0, 'linux'],
    ['Mozilla/5.0 (X11; CrOS x86_64 14541.0.0)', 0, 'linux'],
    ['SomethingElse/1.0', 0, 'unknown'],
  ] as const)('reads the OS of %s (%i touch points)', (userAgent, touchPoints, os) => {
    expect(osOf(userAgent, touchPoints)).toBe(os);
  });

  it.each([
    ['(Linux; Android 15; K)', true, false],
    ['(Windows NT 10.0)', false, true],
    ['SomethingElse/1.0', false, false],
  ] as const)('flags %s', (userAgent, isMobile, isDesktop) => {
    const { device } = createWebPlatform(fakeEnv({ userAgent }).env);
    expect([device.isMobile, device.isDesktop]).toEqual([isMobile, isDesktop]);
  });

  it('reads isTouch from the pointer media query at each access', () => {
    const { env, media } = fakeEnv();
    const { device } = createWebPlatform(env);
    expect(device.isTouch).toBe(false);
    media.coarse = true;
    expect(device.isTouch).toBe(true);
  });

  it('reads the safe-area insets and removes its probe', () => {
    const { env, padding, probes } = fakeEnv();
    const { device } = createWebPlatform(env);
    expect(device.safeAreaInsets()).toEqual({ top: 0, right: 0, bottom: 0, left: 0 });
    Object.assign(padding, { paddingTop: '47px', paddingBottom: '34.5px' });
    expect(device.safeAreaInsets()).toEqual({ top: 47, right: 0, bottom: 34.5, left: 0 });
    expect(probes.at(-1)?.style.cssText).toContain('padding-left:env(safe-area-inset-left,0px)');
    expect(probes.map((p) => p.attached)).toEqual([false, false]);
  });
});

describe('orientation', () => {
  it('locks and unlocks where the browser can', async () => {
    const target = { lock: vi.fn(() => Promise.resolve()), unlock: vi.fn() };
    const { orientation } = createWebPlatform(fakeEnv({ orientation: target }).env);
    expect(await orientation.lock('landscape')).toBe(true);
    expect(target.lock).toHaveBeenCalledWith('landscape');
    orientation.unlock();
    expect(target.unlock).toHaveBeenCalled();
  });

  it('reports false, without throwing, when refused or unsupported', async () => {
    const refused = {
      lock: () => Promise.reject(new Error('NotSupportedError')),
      unlock: () => {
        throw new Error('NotSupportedError');
      },
    };
    for (const target of [refused, {}, undefined]) {
      const { orientation } = createWebPlatform(fakeEnv({ orientation: target }).env);
      expect(await orientation.lock('portrait')).toBe(false);
      expect(() => orientation.unlock()).not.toThrow();
    }
  });
});

describe('iap and ads', () => {
  it('are unsupported', async () => {
    const { iap, ads } = createWebPlatform(fakeEnv().env);
    await expect(
      Promise.all([iap.purchase('p'), iap.restore(), ads.showInterstitial('a'), ads.showRewarded('a')]),
    ).resolves.toEqual(['unsupported', 'unsupported', 'unsupported', 'unsupported']);
  });
});
