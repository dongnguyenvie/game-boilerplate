import type { RendererAdapter } from '@repo/engine';

import { ThreeRenderer } from './three-renderer';

export function createThreeRenderer(): RendererAdapter {
  return new ThreeRenderer();
}
