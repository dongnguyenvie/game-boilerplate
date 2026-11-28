import { afterEach, describe, expect, it, vi } from 'vitest';

import type { Platform } from '../src/platform';
import { createRegistry, type PlatformAdapter } from '../src/registry';
import { createWebPlatform } from '../src/web/web-platform';
import { fakeEnv } from './fakes';

const web = (): Platform => createWebPlatform(fakeEnv().env);

function adapter(id: string, supported = true): PlatformAdapter {
  return { id, isSupported: () => supported, create: vi.fn(() => ({ ...web(), id })) };
}

describe('detect', () => {
  it('returns the web platform when nothing is registered', () => {
    expect(createRegistry(web).detect().id).toBe('web');
  });

  it('falls back to web when no adapter is supported', () => {
    const registry = createRegistry(web);
    const tauri = adapter('tauri', false);
    registry.registerPlatform(tauri);
    expect(registry.detect().id).toBe('web');
    expect(tauri.create).not.toHaveBeenCalled();
  });

  it('asks the adapter registered last first, and skips unsupported ones', () => {
    const registry = createRegistry(web);
    registry.registerPlatform(adapter('capacitor'));
    registry.registerPlatform(adapter('tauri'));
    registry.registerPlatform(adapter('other', false));
    expect(registry.detect().id).toBe('tauri');
  });

  it('replaces an adapter registered again with the same id', () => {
    const registry = createRegistry(web);
    const first = adapter('tauri');
    const second = adapter('tauri');
    registry.registerPlatform(first);
    registry.registerPlatform(second);
    registry.detect();
    expect(first.create).not.toHaveBeenCalled();
    expect(second.create).toHaveBeenCalledTimes(1);
  });

  it('creates the platform once', () => {
    const registry = createRegistry(web);
    const tauri = adapter('tauri');
    registry.registerPlatform(tauri);
    expect(registry.detect()).toBe(registry.detect());
    expect(tauri.create).toHaveBeenCalledTimes(1);
  });

  it('refuses an adapter registered too late', () => {
    const registry = createRegistry(web);
    registry.detect();
    expect(() => registry.registerPlatform(adapter('tauri'))).toThrow(/after detect/);
  });
});

describe('the shared registry', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  it('is shared by two copies of the package, as with a separately bundled adapter', async () => {
    const shell = await import('../src/index');
    vi.resetModules();
    const game = await import('../src/index');
    expect(game).not.toBe(shell);
    shell.registerPlatform(adapter('capacitor'));
    expect(game.detect().id).toBe('capacitor');
    expect(shell.detect()).toBe(game.detect());
  });
});
