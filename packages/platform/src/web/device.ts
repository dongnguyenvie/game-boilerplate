// The user agent decides only `os`. Touch comes from the pointer media query (client spec: no UA sniffing).
import type { PlatformDevice, PlatformOs, SafeAreaInsets } from '../platform';

export function osOf(userAgent: string, maxTouchPoints: number): PlatformOs {
  if (/iPhone|iPad|iPod/.test(userAgent)) return 'ios';
  // iPadOS asks for desktop sites with a Mac user agent; no Mac has a touchscreen.
  if (/Macintosh/.test(userAgent)) return maxTouchPoints > 1 ? 'ios' : 'macos';
  if (/Android/.test(userAgent)) return 'android';
  if (/Windows/.test(userAgent)) return 'windows';
  if (/Linux|CrOS/.test(userAgent)) return 'linux';
  return 'unknown';
}

const SIDES = ['top', 'right', 'bottom', 'left'] as const;

/** Script cannot read `env()` itself: a hidden element takes the insets as padding. */
function safeAreaInsets(win: Window, doc: Document): SafeAreaInsets {
  const probe = doc.createElement('div');
  probe.style.cssText =
    'position:fixed;visibility:hidden;pointer-events:none;' +
    SIDES.map((side) => `padding-${side}:env(safe-area-inset-${side},0px)`).join(';');
  doc.documentElement.append(probe);
  const style = win.getComputedStyle(probe);
  const px = (value: string): number => Number.parseFloat(value) || 0;
  const insets = {
    top: px(style.paddingTop),
    right: px(style.paddingRight),
    bottom: px(style.paddingBottom),
    left: px(style.paddingLeft),
  };
  probe.remove();
  return insets;
}

export function webDevice(win: Window, doc: Document, nav: Navigator): PlatformDevice {
  const os = osOf(nav.userAgent, nav.maxTouchPoints);
  const isMobile = os === 'ios' || os === 'android';
  return {
    os,
    isMobile,
    isDesktop: !isMobile && os !== 'unknown',
    get isTouch() {
      return win.matchMedia('(pointer: coarse)').matches;
    },
    safeAreaInsets: () => safeAreaInsets(win, doc),
  };
}
