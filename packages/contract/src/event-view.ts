/** Cursor over the SAB event ring (tier A/D) or over one tier-B frame's events. */
export interface EventCursor {
  /**
   * Copies the next event into `out` (`Event.WORDS` words; `outF32` is a view of the same memory,
   * for the float fields). Returns false when there is none.
   */
  next(out: Uint32Array, outF32: Float32Array): boolean;
}
