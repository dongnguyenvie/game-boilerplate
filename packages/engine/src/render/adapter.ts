// The renderer interface the engine drives (§8.7).
import type { FrameView, StaticView } from '@repo/contract';

export interface RendererOptions {
  dpr: number;
  backend?: 'auto' | 'webgl2' | 'webgpu';
  antialias: boolean;
  debug: boolean;
}

/** World units; renderers map sim (x, y, z) to their axes. */
export interface CameraState {
  targetX: number;
  targetY: number;
  /** World units visible vertically. */
  zoom: number;
  /** Radians from straight down (three only). */
  tilt: number;
}

/** World AABB of the view. */
export interface ViewRect {
  cx: number;
  cy: number;
  halfW: number;
  halfH: number;
}

export interface RenderStats {
  drawCalls: number;
  triangles: number;
  uploadMs: number;
  backend: string;
}

export interface RendererAdapter {
  init(canvas: HTMLCanvasElement, opts: RendererOptions): Promise<void>;
  applyStatic(view: StaticView): void;
  draw(prev: FrameView, curr: FrameView, alpha: number): void;
  /** CSS px. */
  resize(w: number, h: number, dpr: number): void;
  setCamera(cam: Readonly<CameraState>): void;
  viewRect(out: ViewRect): void;
  /** Screen CSS px → world point on the ground plane, into `out` (length 2). false if it misses. */
  screenToWorld(sx: number, sy: number, out: Float32Array): boolean;
  stats(out: RenderStats): void;
  onDeviceLost?(cb: () => void): void;
  dispose(): void;
}
