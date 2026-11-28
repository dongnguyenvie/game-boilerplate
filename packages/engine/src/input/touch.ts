// Twin virtual sticks → ActionState. The left half of the target moves (analog), the right half aims
// and holds Fire while the stick is past its dead zone; a short tap there fires once toward the
// facing direction. Each stick is centred where its finger lands. State is preallocated, so no
// event allocates here.
import { Action, AimSource, type ActionState, type InputDevice } from './actions';

/** CSS px from the stick's origin to full deflection. */
export const TOUCH_STICK_RADIUS = 60;
/** Fractions of the radius. The aim one is wider, so a shaky tap stays a tap. */
const MOVE_DEAD_ZONE = 0.1;
const AIM_DEAD_ZONE = 0.2;
/** A longer touch that never left the dead zone does not fire. */
const TAP_MS = 250;

/** What an overlay draws. Positions are client CSS px. */
export interface TouchStick {
  readonly active: boolean;
  readonly originX: number;
  readonly originY: number;
  /** Offset from the origin, clamped to the radius. */
  readonly knobX: number;
  readonly knobY: number;
}

class Stick implements TouchStick {
  pointerId = -1;
  active = false;
  originX = 0;
  originY = 0;
  knobX = 0;
  knobY = 0;
  downMs = 0;
  /** Left the dead zone at least once, so the release is not a tap. */
  dragged = false;
}

export class TouchDevice implements InputDevice {
  private readonly moveStick = new Stick();
  private readonly aimStick = new Stick();
  private target: HTMLElement | null = null;
  private state: ActionState | null = null;
  private changes = 0;

  get move(): TouchStick {
    return this.moveStick;
  }

  get aim(): TouchStick {
    return this.aimStick;
  }

  /** Bumped when a stick changes, so an overlay can skip unchanged frames. */
  get version(): number {
    return this.changes;
  }

  attach(target: HTMLElement, state: ActionState): void {
    this.detach();
    this.target = target;
    this.state = state;
    target.addEventListener('pointerdown', this.onPointerDown);
    target.addEventListener('pointermove', this.onPointerMove);
    target.addEventListener('pointerup', this.onPointerUp);
    target.addEventListener('pointercancel', this.onPointerCancel);
    target.addEventListener('lostpointercapture', this.onPointerCancel);
    target.addEventListener('contextmenu', this.onContextMenu);
    window.addEventListener('blur', this.onBlur);
    document.addEventListener('visibilitychange', this.onBlur);
  }

  detach(): void {
    const t = this.target;
    if (!t) return;
    this.reset();
    t.removeEventListener('pointerdown', this.onPointerDown);
    t.removeEventListener('pointermove', this.onPointerMove);
    t.removeEventListener('pointerup', this.onPointerUp);
    t.removeEventListener('pointercancel', this.onPointerCancel);
    t.removeEventListener('lostpointercapture', this.onPointerCancel);
    t.removeEventListener('contextmenu', this.onContextMenu);
    window.removeEventListener('blur', this.onBlur);
    document.removeEventListener('visibilitychange', this.onBlur);
    this.target = null;
    this.state = null;
  }

  /** Lets go of both sticks. */
  reset(): void {
    this.end(this.moveStick);
    this.end(this.aimStick);
  }

  private readonly onPointerDown = (e: PointerEvent): void => {
    const s = this.state;
    const t = this.target;
    if (e.pointerType !== 'touch' || !s || !t) return;
    e.preventDefault();
    const stick = e.offsetX < t.clientWidth / 2 ? this.moveStick : this.aimStick;
    // A second finger on the same half is ignored.
    if (stick.active) return;
    stick.active = true;
    stick.pointerId = e.pointerId;
    stick.originX = e.clientX;
    stick.originY = e.clientY;
    stick.knobX = 0;
    stick.knobY = 0;
    stick.downMs = e.timeStamp;
    stick.dragged = false;
    if (s.aimSource !== AimSource.Direction) {
      // Taking over from the mouse: keep the player's facing until the aim stick says otherwise.
      s.aimSource = AimSource.Direction;
      s.aimX = 0;
      s.aimY = 0;
    }
    this.changes++;
  };

  private readonly onPointerMove = (e: PointerEvent): void => {
    const stick = this.stickOf(e.pointerId);
    const s = this.state;
    if (!stick || !s) return;
    const dx = e.clientX - stick.originX;
    const dy = e.clientY - stick.originY;
    const len = Math.sqrt(dx * dx + dy * dy);
    const clamp = len > TOUCH_STICK_RADIUS ? TOUCH_STICK_RADIUS / len : 1;
    stick.knobX = dx * clamp;
    stick.knobY = dy * clamp;
    this.changes++;
    const mag = Math.min(1, len / TOUCH_STICK_RADIUS);
    // Screen y is down, sim y is up.
    if (stick === this.moveStick) {
      // Rescaled, so the speed starts at 0 at the edge of the dead zone.
      const k = mag > MOVE_DEAD_ZONE ? (mag - MOVE_DEAD_ZONE) / (1 - MOVE_DEAD_ZONE) / len : 0;
      s.moveX = dx * k;
      s.moveY = -dy * k;
    } else if (mag > AIM_DEAD_ZONE) {
      stick.dragged = true;
      s.aimSource = AimSource.Direction;
      s.aimX = dx / len;
      s.aimY = -dy / len;
      s.press(Action.Fire);
    } else if (stick.dragged) {
      s.release(Action.Fire);
    }
  };

  private readonly onPointerUp = (e: PointerEvent): void => {
    const stick = this.stickOf(e.pointerId);
    const s = this.state;
    if (!stick || !s) return;
    if (stick === this.aimStick && !stick.dragged && e.timeStamp - stick.downMs <= TAP_MS) {
      // The sampler sends the press edge even though the button is already up again.
      s.press(Action.Fire);
      s.release(Action.Fire);
    }
    this.end(stick);
  };

  private readonly onPointerCancel = (e: PointerEvent): void => {
    const stick = this.stickOf(e.pointerId);
    if (stick) this.end(stick);
  };

  private readonly onBlur = (): void => {
    this.reset();
  };

  private readonly onContextMenu = (e: Event): void => {
    e.preventDefault();
  };

  private stickOf(pointerId: number): Stick | null {
    if (this.moveStick.active && this.moveStick.pointerId === pointerId) return this.moveStick;
    if (this.aimStick.active && this.aimStick.pointerId === pointerId) return this.aimStick;
    return null;
  }

  private end(stick: Stick): void {
    if (!stick.active) return;
    stick.active = false;
    stick.pointerId = -1;
    this.changes++;
    const s = this.state;
    if (!s) return;
    if (stick === this.moveStick) {
      s.moveX = 0;
      s.moveY = 0;
    } else if (stick.dragged) {
      // Only a stick that held Fire releases it. aimX/aimY stay: the player keeps facing that way.
      s.release(Action.Fire);
    }
  }
}
