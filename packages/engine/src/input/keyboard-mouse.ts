// Keyboard + mouse → ActionState (touch pointers belong to TouchDevice). Handlers only write into the state; lookups go through Maps built
// once here.
import { AimSource, type Action, type ActionState, type InputDevice } from './actions';
import type { Bindings } from './bindings';

export class KeyboardMouseDevice implements InputDevice {
  private readonly keys: Map<string, Action>;
  private readonly buttons: Map<number, Action>;
  private target: HTMLElement | null = null;
  private state: ActionState | null = null;

  constructor(bindings: Bindings) {
    this.keys = new Map(Object.entries(bindings.keys));
    this.buttons = new Map(Object.entries(bindings.mouseButtons).map(([k, v]) => [Number(k), v]));
  }

  attach(target: HTMLElement, state: ActionState): void {
    this.detach();
    this.target = target;
    this.state = state;
    window.addEventListener('keydown', this.onKeyDown);
    window.addEventListener('keyup', this.onKeyUp);
    window.addEventListener('blur', this.onBlur);
    target.addEventListener('pointerdown', this.onPointerDown);
    window.addEventListener('pointerup', this.onPointerUp);
    target.addEventListener('pointermove', this.onPointerMove);
    target.addEventListener('contextmenu', this.onContextMenu);
  }

  detach(): void {
    const t = this.target;
    if (!t) return;
    window.removeEventListener('keydown', this.onKeyDown);
    window.removeEventListener('keyup', this.onKeyUp);
    window.removeEventListener('blur', this.onBlur);
    t.removeEventListener('pointerdown', this.onPointerDown);
    window.removeEventListener('pointerup', this.onPointerUp);
    t.removeEventListener('pointermove', this.onPointerMove);
    t.removeEventListener('contextmenu', this.onContextMenu);
    this.target = null;
    this.state = null;
  }

  private readonly onKeyDown = (e: KeyboardEvent): void => {
    const a = this.keys.get(e.code);
    if (a === undefined || !this.state) return;
    e.preventDefault();
    if (!e.repeat) this.state.press(a);
  };

  private readonly onKeyUp = (e: KeyboardEvent): void => {
    const a = this.keys.get(e.code);
    if (a !== undefined) this.state?.release(a);
  };

  private readonly onBlur = (): void => {
    this.state?.clear();
  };

  private readonly onPointerDown = (e: PointerEvent): void => {
    if (e.pointerType === 'touch') return;
    this.move(e);
    const a = this.buttons.get(e.button);
    if (a !== undefined) this.state?.press(a);
  };

  private readonly onPointerUp = (e: PointerEvent): void => {
    if (e.pointerType === 'touch') return;
    const a = this.buttons.get(e.button);
    if (a !== undefined) this.state?.release(a);
  };

  private readonly onPointerMove = (e: PointerEvent): void => {
    if (e.pointerType === 'touch') return;
    this.move(e);
  };

  private readonly onContextMenu = (e: Event): void => {
    e.preventDefault();
  };

  private move(e: PointerEvent): void {
    const s = this.state;
    if (!s) return;
    // Relative to the target (the listeners are on it, and the canvas has no children or padding).
    // `getBoundingClientRect` here would allocate a rect on every pointer move.
    s.pointerX = e.offsetX;
    s.pointerY = e.offsetY;
    s.pointerSeen = true;
    s.aimSource = AimSource.Pointer;
  }
}
