// The TypeScript twin of `Command::input/join/leave` (crates/sim/contract/src/command.rs).
// `at` is the word index of the command in `out`. Nothing here allocates.
import { Command, CommandKind } from './gen/layout';

const MOVE_SCALE = 32767;
const TURN_SCALE = 65536;
const INV_TAU = 1 / (Math.PI * 2);

function head(kind: CommandKind, player: number): number {
  return kind | ((player & 0xff) << 8);
}

function moveQ(v: number): number {
  const clamped = v < -1 ? -1 : v > 1 ? 1 : v;
  return Math.round(clamped * MOVE_SCALE) & 0xffff;
}

function aimQ(rad: number): number {
  const turns = rad * INV_TAU;
  return Math.round((turns - Math.floor(turns)) * TURN_SCALE) & 0xffff;
}

function write(out: Uint32Array, at: number, h: number, buttons: number, move: number, aim: number): void {
  out[at + Command.HEAD] = h;
  out[at + Command.BUTTONS] = buttons;
  out[at + Command.MOVE_XY] = move;
  out[at + Command.AIM] = aim;
}

/** `moveX`/`moveY` are -1..1. */
export function packInput(
  out: Uint32Array,
  at: number,
  player: number,
  buttons: number,
  moveX: number,
  moveY: number,
  aimRad: number,
): void {
  write(out, at, head(CommandKind.Input, player), buttons, moveQ(moveX) | (moveQ(moveY) << 16), aimQ(aimRad));
}

export function packJoin(out: Uint32Array, at: number, player: number, bot: boolean): void {
  write(out, at, head(CommandKind.Join, player), bot ? 1 : 0, 0, 0);
}

export function packLeave(out: Uint32Array, at: number, player: number): void {
  write(out, at, head(CommandKind.Leave, player), 0, 0, 0);
}
