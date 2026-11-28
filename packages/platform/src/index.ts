import { createRegistry, type RegistryState } from './registry';

export type {
  MonetizationResult,
  OrientationKind,
  Platform,
  PlatformAds,
  PlatformDevice,
  PlatformHaptics,
  PlatformIap,
  PlatformLifecycle,
  PlatformOrientation,
  PlatformOs,
  PlatformStorage,
  SafeAreaInsets,
  Unlisten,
} from './platform';
export { createRegistry, type PlatformAdapter, type PlatformRegistry } from './registry';
export { unsupportedAds, unsupportedIap } from './stubs';
export { createWebPlatform, type WebEnv } from './web/web-platform';

// On globalThis, so a shell whose adapter is bundled apart from the game shares the same registry.
const KEY = Symbol.for('@repo/platform.registry');
const scope = globalThis as { [KEY]?: RegistryState };
const registry = createRegistry(undefined, (scope[KEY] ??= { adapters: [], platform: null }));

export const registerPlatform = registry.registerPlatform;
export const detect = registry.detect;
