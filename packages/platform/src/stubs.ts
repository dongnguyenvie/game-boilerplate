// IAP and ads where there is no implementation. Adapters reuse these until they add their own.
import type { PlatformAds, PlatformIap } from './platform';

const unsupported = (): Promise<'unsupported'> => Promise.resolve('unsupported');

export const unsupportedIap: PlatformIap = { purchase: unsupported, restore: unsupported };

export const unsupportedAds: PlatformAds = { showInterstitial: unsupported, showRewarded: unsupported };
