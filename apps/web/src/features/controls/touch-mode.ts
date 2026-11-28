// Whether the page is in touch mode. No user-agent sniffing: the pointer media query at start, then
// whichever kind of input was used last (controls.ts). `?touch=1|0` forces it.
import { detect } from '@repo/platform';

/** `?touch=1` → true, `?touch=0` → false, otherwise not forced. */
export function forcedTouch(search: string): boolean | null {
  const v = new URLSearchParams(search).get('touch');
  return v === '1' ? true : v === '0' ? false : null;
}

export function startsInTouch(search: string): boolean {
  return forcedTouch(search) ?? detect().device.isTouch;
}
