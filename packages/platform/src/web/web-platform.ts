import type { Platform } from '../platform';
import { unsupportedAds, unsupportedIap } from '../stubs';
import { webDevice } from './device';
import { webHaptics } from './haptics';
import { webLifecycle } from './lifecycle';
import { webOrientation } from './orientation';
import { webStorage } from './storage';

/** The browser objects the web platform uses. Tests pass fakes. */
export interface WebEnv {
  window: Window;
  document: Document;
  navigator: Navigator;
  screen: Screen | undefined;
  /** May throw: reading `localStorage` is itself refused when site data is blocked. */
  localStorage(): Storage;
}

function browserEnv(): WebEnv {
  return { window, document, navigator, screen: globalThis.screen, localStorage: () => localStorage };
}

/** Needs a page (not a worker). Adapters for web-view shells can spread it and replace what differs. */
export function createWebPlatform(env: WebEnv = browserEnv()): Platform {
  return {
    id: 'web',
    storage: webStorage(() => env.localStorage()),
    lifecycle: webLifecycle(env.window, env.document),
    haptics: webHaptics(env.navigator),
    device: webDevice(env.window, env.document, env.navigator),
    orientation: webOrientation(env.screen),
    iap: unsupportedIap,
    ads: unsupportedAds,
  };
}
