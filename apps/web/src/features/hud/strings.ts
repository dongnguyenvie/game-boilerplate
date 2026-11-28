// Prebuilt strings, so HUD updates never format numbers (spec §11). Values above a table clamp to its max.

export const HELP_KEYS = 'WASD move · mouse aim · click / space fire · F3 debug';
export const HELP_TOUCH = 'left thumb moves · right thumb aims and fires · tap right to shoot';

export const INT_MAX = 9999;
export const INT_STR: readonly string[] = Array.from({ length: INT_MAX + 1 }, (_, i) => String(i));
/** `scaleX(0.37)` for 0..100 %. */
export const PCT_SCALE: readonly string[] = Array.from({ length: 101 }, (_, i) => `scaleX(${i / 100})`);
/** Scoreboard and killfeed names by slot: the local player, a bot (from the frame's player flags), a human. */
export const YOU_NAME = 'You';
export const BOT_NAME: readonly string[] = Array.from({ length: 8 }, (_, i) => `BOT ${i + 1}`);
export const HUMAN_NAME: readonly string[] = Array.from({ length: 8 }, (_, i) => `P${i + 1}`);
/** One decimal: index = value × 10, for 0.0..99.9. */
export const DEC1_STR: readonly string[] = Array.from({ length: 1000 }, (_, i) => (i / 10).toFixed(1));

export function int(n: number): string {
  const i = n < 0 ? 0 : n > INT_MAX ? INT_MAX : Math.round(n);
  return INT_STR[i] as string;
}

export const COUNT_MAX = 999_999;
/** `000`..`999`: the low digits of a count above INT_MAX. */
const PAD3: readonly string[] = Array.from({ length: 1000 }, (_, i) => String(i).padStart(3, '0'));

/** Like `int`, up to 6 digits. Above INT_MAX it joins two table strings, so call it at HUD rate only. */
export function count(n: number): string {
  const i = n < 0 ? 0 : n > COUNT_MAX ? COUNT_MAX : Math.round(n);
  if (i <= INT_MAX) return INT_STR[i] as string;
  return (INT_STR[(i / 1000) | 0] as string) + (PAD3[i % 1000] as string);
}

export function dec1(n: number): string {
  const i = n < 0 ? 0 : n >= 99.9 ? 999 : Math.round(n * 10);
  return DEC1_STR[i] as string;
}
