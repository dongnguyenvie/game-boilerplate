import type { RendererOptions, SimConfig } from '@repo/engine';

/** Query overrides: ?seed=, ?deco= (or ?decos=), ?hz=30|60, ?backend=webgl2|webgpu, ?dpr=, ?zoom=, ?debug. */
export interface AppConfig {
  sim: SimConfig;
  renderer: RendererOptions;
  localPlayer: number;
  /** The device pixel ratio to render a canvas of this CSS size at. */
  dprFor(cssWidth: number, cssHeight: number): number;
  /** World units visible vertically. `?zoom=220` shows the whole arena (render stress). */
  zoom: number;
}

const DEFAULT_ZOOM = 28;
const DEFAULT_DECOS = 50_000;
/** The default when the page starts in touch mode (docs/decisions.md). */
const TOUCH_DECOS = 8_000;
/** Phones report 3 and more; the extra pixels cost fill rate and show little. */
const MAX_DPR = 2;
/**
 * Touch mode also caps the canvas at about one 1080p frame. A phone keeps (or nearly keeps) DPR 2,
 * a tablet stops at 1.2–1.5 where DPR 2 would draw 4–6 MP on a mobile GPU (docs/decisions.md).
 */
const TOUCH_MAX_PIXELS = 1920 * 1080;

function int(q: URLSearchParams, key: string, fallback: number, min: number, max: number): number {
  const v = Number(q.get(key));
  return q.has(key) && Number.isFinite(v) ? Math.min(max, Math.max(min, Math.floor(v))) : fallback;
}

/**
 * `device` capped at MAX_DPR; in touch mode also to TOUCH_MAX_PIXELS, never below 1 for that. A
 * `forced` value (`?dpr=`) is used as it is.
 */
export function cappedDpr(device: number, cssW: number, cssH: number, touch: boolean, forced: number | null): number {
  if (forced !== null) return forced;
  const dpr = Math.min(device || 1, MAX_DPR);
  if (!touch || cssW <= 0 || cssH <= 0) return dpr;
  return Math.min(dpr, Math.max(1, Math.sqrt(TOUCH_MAX_PIXELS / (cssW * cssH))));
}

/** `?dpr=0.5..4`, for comparing resolutions on a real device. */
function forcedDpr(q: URLSearchParams): number | null {
  const v = Number(q.get('dpr'));
  return q.has('dpr') && Number.isFinite(v) ? Math.min(4, Math.max(0.5, v)) : null;
}

/** `touch`: the page starts in touch mode, which lowers the defaults. */
export function readConfig(search: string, touch: boolean): AppConfig {
  const q = new URLSearchParams(search);
  const backend = q.get('backend');
  const dpr = forcedDpr(q);
  // Read at each resize: the ratio changes with browser zoom and between screens.
  const dprFor = (w: number, h: number): number => cappedDpr(window.devicePixelRatio, w, h, touch, dpr);
  return {
    sim: {
      seed: int(q, 'seed', 1, 0, Number.MAX_SAFE_INTEGER),
      tickHz: q.get('hz') === '30' ? 30 : 60,
      decoCount: int(q, q.has('decos') ? 'decos' : 'deco', touch ? TOUCH_DECOS : DEFAULT_DECOS, 0, 65_536),
      botMask: 0xfe,
    },
    renderer: {
      dpr: dprFor(window.innerWidth, window.innerHeight),
      backend: backend === 'webgl2' || backend === 'webgpu' ? backend : 'auto',
      antialias: true,
      debug: q.has('debug'),
    },
    localPlayer: 0,
    dprFor,
    zoom: int(q, 'zoom', DEFAULT_ZOOM, 4, 400),
  };
}
