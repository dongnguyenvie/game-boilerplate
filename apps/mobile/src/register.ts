// The shell's own script, which runs ahead of the game's in the bundled page (scripts/build-www.mjs).
import { registerPlatform } from '@repo/platform';

import { capacitorAdapter } from './capacitor-platform';

/** `MOBILE_QUERY` at build time, without the `?`. */
declare const __MOBILE_QUERY__: string;

registerPlatform(capacitorAdapter);

// A native app has no address bar, so the game's query options are fixed when the page is built.
if (__MOBILE_QUERY__ && !location.search) history.replaceState(null, '', `?${__MOBILE_QUERY__}`);
