// Smooth follow of the local player's interpolated position (critically damped, frame-rate independent).
import type { CameraState } from '@repo/engine';

const TILT = 0.6;
/** 1/e time of the follow lag, ms. */
const LAG_MS = 90;

export class FollowCamera {
  readonly state: CameraState;
  private placed = false;

  constructor(zoom: number) {
    this.state = { targetX: 0, targetY: 0, zoom, tilt: TILT };
  }

  update(x: number, y: number, frameMs: number): void {
    const s = this.state;
    if (!this.placed) {
      s.targetX = x;
      s.targetY = y;
      this.placed = true;
      return;
    }
    const k = 1 - Math.exp(-Math.min(frameMs, 100) / LAG_MS);
    s.targetX += (x - s.targetX) * k;
    s.targetY += (y - s.targetY) * k;
  }

  /** Jump without smoothing (respawn, resync). */
  snap(): void {
    this.placed = false;
  }
}
