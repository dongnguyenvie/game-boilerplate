import type { RendererAdapter } from '@repo/engine';

import { PixiRenderer } from './pixi-renderer';

export function createPixiRenderer(): RendererAdapter {
  return new PixiRenderer();
}
