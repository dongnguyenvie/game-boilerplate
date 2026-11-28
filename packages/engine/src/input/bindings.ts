import { Action } from './actions';

/** Plain data, so the app can save it. */
export interface Bindings {
  /** `KeyboardEvent.code` → action. */
  keys: Readonly<Record<string, Action>>;
  /** `MouseEvent.button` → action. */
  mouseButtons: Readonly<Record<number, Action>>;
}

export const DEFAULT_BINDINGS: Bindings = {
  keys: {
    KeyW: Action.MoveUp,
    KeyS: Action.MoveDown,
    KeyA: Action.MoveLeft,
    KeyD: Action.MoveRight,
    ArrowUp: Action.MoveUp,
    ArrowDown: Action.MoveDown,
    ArrowLeft: Action.MoveLeft,
    ArrowRight: Action.MoveRight,
    Space: Action.Fire,
    F3: Action.ToggleDebug,
  },
  mouseButtons: { 0: Action.Fire },
};
