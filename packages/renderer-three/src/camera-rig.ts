// PerspectiveCamera over the arena: target, zoom (world units visible vertically) and tilt.
import { PerspectiveCamera, Vector3 } from 'three/webgpu';
import type { CameraState, ViewRect } from '@repo/engine';

const FOV = 50;
const HALF_FOV_TAN = Math.tan(((FOV / 2) * Math.PI) / 180);
const FAR_T = 1e4;

export class CameraRig {
  readonly camera = new PerspectiveCamera(FOV, 1, 0.1, 2000);
  private width = 1;
  private height = 1;
  private readonly tmp = new Vector3();
  private readonly corner = new Float32Array(2);

  constructor() {
    // `set` writes the world matrices itself; without this three updates them again in every render.
    this.camera.matrixWorldAutoUpdate = false;
  }

  resize(w: number, h: number): void {
    this.width = Math.max(1, w);
    this.height = Math.max(1, h);
    this.camera.aspect = this.width / this.height;
    this.camera.updateProjectionMatrix();
  }

  set(cam: Readonly<CameraState>): void {
    const d = cam.zoom / 2 / HALF_FOV_TAN;
    const tx = cam.targetX;
    const tz = -cam.targetY;
    this.camera.position.set(tx, d * Math.cos(cam.tilt), tz + d * Math.sin(cam.tilt));
    // Looking from there at the target is a pitch about x (screen up = sim +y = three -z). `lookAt`
    // gives the same result but updates and decomposes the world matrix once more.
    this.camera.rotation.x = cam.tilt - Math.PI / 2;
    // No parent and no scale, so the world matrix is the local one. `updateMatrixWorld` would also
    // decompose it, and skips it altogether while matrixWorldAutoUpdate is false.
    this.camera.updateMatrix();
    this.camera.matrixWorld.copy(this.camera.matrix);
    this.camera.matrixWorldInverse.copy(this.camera.matrix).invert();
  }

  /** NDC → sim point on the ground (y = 0). false when the ray points away from the ground. */
  private ndcToWorld(nx: number, ny: number, out: Float32Array): boolean {
    const o = this.camera.position;
    const p = this.tmp.set(nx, ny, 0.5).unproject(this.camera);
    const dx = p.x - o.x;
    const dy = p.y - o.y;
    const dz = p.z - o.z;
    let t = dy < -1e-6 ? -o.y / dy : FAR_T;
    if (t > FAR_T) t = FAR_T;
    out[0] = o.x + dx * t;
    out[1] = -(o.z + dz * t);
    return dy < -1e-6;
  }

  screenToWorld(sx: number, sy: number, out: Float32Array): boolean {
    return this.ndcToWorld((sx / this.width) * 2 - 1, 1 - (sy / this.height) * 2, out);
  }

  viewRect(out: ViewRect): void {
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    const c = this.corner;
    for (let i = 0; i < 4; i++) {
      this.ndcToWorld(i & 1 ? 1 : -1, i & 2 ? 1 : -1, c);
      const x = c[0] as number;
      const y = c[1] as number;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    out.cx = (minX + maxX) / 2;
    out.cy = (minY + maxY) / 2;
    out.halfW = (maxX - minX) / 2;
    out.halfH = (maxY - minY) / 2;
  }
}
