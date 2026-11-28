// ActionState → Command words, sent only on change or every 500 ms (§9.2–9.3).
import { C, Command, packInput } from '@repo/contract';

import { Action, type ActionState } from './actions';

export interface CommandSink {
  push(words: Uint32Array, at: number): boolean;
}

const RESEND_MS = 500;

export class InputSampler {
  readonly state: ActionState;
  private readonly sink: CommandSink;
  private readonly player: number;
  private readonly words = new Uint32Array(Command.WORDS);
  private readonly last = new Uint32Array(Command.WORDS);
  private lastSentMs = -Infinity;
  private hasLast = false;

  constructor(state: ActionState, sink: CommandSink, player: number) {
    this.state = state;
    this.sink = sink;
    this.player = player;
  }

  sample(aimWorldX: number, aimWorldY: number, selfX: number, selfY: number): void {
    const s = this.state;
    const d = s.down;
    const p = s.pressed;
    let mx = d[Action.MoveRight]! - d[Action.MoveLeft]!;
    let my = d[Action.MoveUp]! - d[Action.MoveDown]!;
    if (mx !== 0 && my !== 0) {
      mx *= Math.SQRT1_2;
      my *= Math.SQRT1_2;
    } else if (mx === 0 && my === 0) {
      mx = s.moveX;
      my = s.moveY;
    }
    const fire = d[Action.Fire] !== 0 || p[Action.Fire] !== 0;
    const aim = Math.atan2(aimWorldY - selfY, aimWorldX - selfX);
    p[Action.Fire] = 0;
    p[Action.MoveUp] = p[Action.MoveDown] = p[Action.MoveLeft] = p[Action.MoveRight] = 0;

    const w = this.words;
    packInput(w, 0, this.player, fire ? C.BUTTON_FIRE : 0, mx, my, aim);
    const now = performance.now();
    const l = this.last;
    const same = this.hasLast && w[0] === l[0] && w[1] === l[1] && w[2] === l[2] && w[3] === l[3];
    if (same && now - this.lastSentMs < RESEND_MS) return;
    if (!this.sink.push(w, 0)) return;
    l.set(w);
    this.hasLast = true;
    this.lastSentMs = now;
  }

  /** Edge of an app action (e.g. ToggleDebug), consumed by this call. */
  takePressed(a: Action): boolean {
    const p = this.state.pressed;
    const hit = p[a] !== 0;
    p[a] = 0;
    return hit;
  }
}
