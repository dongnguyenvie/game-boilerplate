// Renderer selection. Each renderer is its own dynamic-import chunk, so a page loads only one.
import type { RendererAdapter } from '@repo/engine';

// gen:renderer-select:begin
// The marked blocks are edited by `pnpm gen renderer --keep 2d|3d`.
/** `?renderer=2d` picks PixiJS, any other value three.js (3D). Without it: PixiJS in touch mode. */
export function loadRenderer(search: string, touch: boolean): Promise<RendererAdapter> {
  const kind = new URLSearchParams(search).get('renderer');
  return (kind === null ? touch : kind === '2d') ? load2d() : load3d();
}
// gen:renderer-select:end

// gen:renderer-2d:begin
function load2d(): Promise<RendererAdapter> {
  return import('@repo/renderer-pixi').then((m) => m.createPixiRenderer());
}
// gen:renderer-2d:end

// gen:renderer-3d:begin
function load3d(): Promise<RendererAdapter> {
  return import('@repo/renderer-three').then((m) => m.createThreeRenderer());
}
// gen:renderer-3d:end
