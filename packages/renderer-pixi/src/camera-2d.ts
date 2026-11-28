// Top-down camera: an affine transform on the world container. Sim y is up, screen y is down; tilt is
// ignored. All math is in CSS px.
import type { Container } from 'pixi.js';
import type { CameraState, ViewRect } from '@repo/engine';

export class Camera2d {
  private width = 1;
  private height = 1;
  private targetX = 0;
  private targetY = 0;
  /** World units visible vertically. */
  private zoom = 1;

  constructor(private readonly world: Container) {}

  resize(w: number, h: number): void {
    this.width = Math.max(1, w);
    this.height = Math.max(1, h);
    this.apply();
  }

  set(cam: Readonly<CameraState>): void {
    this.targetX = cam.targetX;
    this.targetY = cam.targetY;
    this.zoom = Math.max(1e-3, cam.zoom);
    this.apply();
  }

  /** CSS px per world unit. */
  private get ppu(): number {
    return this.height / this.zoom;
  }

  private apply(): void {
    const k = this.ppu;
    this.world.scale.set(k, -k);
    this.world.position.set(this.width / 2 - this.targetX * k, this.height / 2 + this.targetY * k);
  }

  screenToWorld(sx: number, sy: number, out: Float32Array): boolean {
    const k = this.ppu;
    out[0] = this.targetX + (sx - this.width / 2) / k;
    out[1] = this.targetY - (sy - this.height / 2) / k;
    return true;
  }

  viewRect(out: ViewRect): void {
    out.cx = this.targetX;
    out.cy = this.targetY;
    out.halfW = this.width / 2 / this.ppu;
    out.halfH = this.zoom / 2;
  }
}
