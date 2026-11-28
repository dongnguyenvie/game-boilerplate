// Ground with a grid, and the walls, as two Graphics in sim units. Rebuilt on a new static version.
import { Container, Graphics } from 'pixi.js';
import type { StaticView } from '@repo/contract';

const GROUND = 0x3b4a3a;
const GRID = 0x47584a;
const WALL = 0x8a8f99;
const GRID_STEP = 5;
const GRID_WIDTH = 0.06;

export class StaticLayer {
  readonly container = new Container();

  build(view: StaticView): void {
    this.clear();
    const half = view.arenaHalf;
    const ground = new Graphics().rect(-half, -half, half * 2, half * 2).fill(GROUND);
    for (let v = -half; v <= half; v += GRID_STEP) {
      ground.moveTo(v, -half).lineTo(v, half);
      ground.moveTo(-half, v).lineTo(half, v);
    }
    ground.stroke({ width: GRID_WIDTH, color: GRID });
    this.container.addChild(ground);

    const n = view.wallCount;
    if (n === 0) return;
    const walls = new Graphics();
    const w = new Float32Array(4);
    for (let i = 0; i < n; i++) {
      view.wall(i, w);
      const minX = w[0] as number;
      const minY = w[1] as number;
      walls.rect(minX, minY, (w[2] as number) - minX, (w[3] as number) - minY);
    }
    walls.fill(WALL);
    this.container.addChild(walls);
  }

  clear(): void {
    const removed = this.container.removeChildren();
    for (let i = 0; i < removed.length; i++) removed[i]?.destroy(true);
  }
}
