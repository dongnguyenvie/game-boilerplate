// Ground plane and walls (one InstancedMesh of boxes) from the StaticView. Rebuilt on a new version.
import {
  BoxGeometry,
  Color,
  Group,
  InstancedMesh,
  Matrix4,
  Mesh,
  MeshBasicNodeMaterial,
  PlaneGeometry,
} from 'three/webgpu';
import { uniform } from 'three/tsl';
import type { StaticView } from '@repo/contract';

import { litSrgb } from './shading';

const WALL_HEIGHT = 1.6;

export function staticMaterial(hex: number): MeshBasicNodeMaterial {
  const m = new MeshBasicNodeMaterial();
  m.colorNode = litSrgb(uniform(new Color(hex)) as never);
  return m;
}

/** Static meshes never move and are almost always on screen: no matrix update, no culling test. */
function freeze(mesh: Mesh): void {
  mesh.updateMatrix();
  mesh.matrixAutoUpdate = false;
  mesh.frustumCulled = false;
}

export class StaticScene {
  readonly group = new Group();

  build(view: StaticView): void {
    this.clear();
    const half = view.arenaHalf;
    const ground = new Mesh(new PlaneGeometry(half * 2, half * 2), staticMaterial(0x3b4a3a));
    ground.rotation.x = -Math.PI / 2;
    freeze(ground);
    this.group.add(ground);

    const n = view.wallCount;
    if (n === 0) return;
    const walls = new InstancedMesh(new BoxGeometry(1, 1, 1), staticMaterial(0x8a8f99), n);
    const m = new Matrix4();
    const w = new Float32Array(4);
    for (let i = 0; i < n; i++) {
      view.wall(i, w);
      const [minX, minY, maxX, maxY] = w as unknown as [number, number, number, number];
      m.makeScale(maxX - minX, WALL_HEIGHT, maxY - minY);
      m.setPosition((minX + maxX) / 2, WALL_HEIGHT / 2, -(minY + maxY) / 2);
      walls.setMatrixAt(i, m);
    }
    walls.instanceMatrix.needsUpdate = true;
    freeze(walls);
    this.group.add(walls);
  }

  clear(): void {
    for (const c of this.group.children) {
      const mesh = c as Mesh;
      mesh.geometry.dispose();
      (mesh.material as { dispose(): void }).dispose();
    }
    this.group.clear();
  }
}
