// Attaches the input devices. Keyboard/mouse and touch are both live; the one used last decides the
// mode: the HUD help line, the stick overlay and the `touch` class on <html>.
import { KeyboardMouseDevice, TouchDevice, type ActionState } from '@repo/engine';

import { bindings } from './bindings';
import { forcedTouch, startsInTouch } from './touch-mode';
import { TouchOverlay } from './touch-overlay';

export interface Controls {
  /** Call once per frame: moves the drawn sticks. */
  frame(): void;
  detach(): void;
}

export function attachControls(
  canvas: HTMLCanvasElement,
  state: ActionState,
  search: string,
  onMode: (touch: boolean) => void,
): Controls {
  const forced = forcedTouch(search);
  const keyboard = new KeyboardMouseDevice(bindings);
  keyboard.attach(canvas, state);
  // `?touch=0` leaves touch off altogether.
  const touch = forced === false ? null : new TouchDevice();
  touch?.attach(canvas, state);
  const overlay = touch ? new TouchOverlay(document.body, touch) : null;

  let touchMode: boolean | null = null;
  const setMode = (on: boolean): void => {
    if (on === touchMode) return;
    touchMode = on;
    if (!on) touch?.reset();
    document.documentElement.classList.toggle('touch', on);
    onMode(on);
  };
  setMode(startsInTouch(search));

  // Capture phase on the window, so the mode is set before a device handles the event.
  const onPointer = (e: PointerEvent): void => {
    setMode(e.pointerType === 'touch');
  };
  const onKey = (e: KeyboardEvent): void => {
    // Typing with an on-screen keyboard is not a switch to a hardware one.
    if (!(e.target instanceof HTMLInputElement)) setMode(false);
  };
  const onMove = (e: PointerEvent): void => {
    if (e.pointerType === 'mouse') setMode(false);
  };
  if (forced === null) {
    window.addEventListener('pointerdown', onPointer, true);
    window.addEventListener('pointermove', onMove, true);
    window.addEventListener('keydown', onKey, true);
  }

  return {
    frame: () => overlay?.frame(),
    detach: () => {
      window.removeEventListener('pointerdown', onPointer, true);
      window.removeEventListener('pointermove', onMove, true);
      window.removeEventListener('keydown', onKey, true);
      keyboard.detach();
      touch?.detach();
      overlay?.dispose();
      document.documentElement.classList.remove('touch');
    },
  };
}
