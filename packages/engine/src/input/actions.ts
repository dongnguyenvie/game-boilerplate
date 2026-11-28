export const Action = { MoveUp: 0, MoveDown: 1, MoveLeft: 2, MoveRight: 3, Fire: 4, ToggleDebug: 5 } as const;
export type Action = (typeof Action)[keyof typeof Action];
export const ACTION_COUNT = 6;

/** Where the aim comes from: a screen point (mouse) or a world direction (touch stick). */
export const AimSource = { Pointer: 0, Direction: 1 } as const;
export type AimSource = (typeof AimSource)[keyof typeof AimSource];

export class ActionState {
  readonly down = new Uint8Array(ACTION_COUNT);
  /** Edge since the last sample; the sampler clears it. */
  readonly pressed = new Uint8Array(ACTION_COUNT);
  /** CSS px relative to the canvas. */
  pointerX = 0;
  pointerY = 0;
  /** True once the pointer has been over the target. */
  pointerSeen = false;
  /** Analog move, length ≤ 1, sim axes (y up). A held Move* action wins over it. */
  moveX = 0;
  moveY = 0;
  /** The device that aimed last owns this. */
  aimSource: AimSource = AimSource.Pointer;
  /** With `AimSource.Direction`: unit vector in sim axes; (0, 0) = keep the player's facing. */
  aimX = 0;
  aimY = 0;

  press(a: Action): void {
    if (this.down[a] === 0) this.pressed[a] = 1;
    this.down[a] = 1;
  }

  release(a: Action): void {
    this.down[a] = 0;
  }

  clear(): void {
    this.down.fill(0);
    this.moveX = 0;
    this.moveY = 0;
  }
}

export interface InputDevice {
  attach(target: HTMLElement, state: ActionState): void;
  detach(): void;
}
