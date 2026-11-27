import { RangeDesc, StaticHeader, Wall } from './gen/layout';

/** Read-only view of the static region. Made once per `static_version`, after it is written. */
export class StaticView {
  readonly version: number;
  readonly arenaHalf: number;
  readonly wallCount: number;
  readonly spawnCount: number;
  readonly rangeCount: number;
  private readonly u32: Uint32Array;
  private readonly f32: Float32Array;
  private readonly wallAt: number;
  private readonly rangeAt: number;

  constructor(buffer: ArrayBufferLike, byteOffset: number, byteLength: number) {
    this.u32 = new Uint32Array(buffer, byteOffset, byteLength >>> 2);
    this.f32 = new Float32Array(buffer, byteOffset, byteLength >>> 2);
    this.version = this.word(StaticHeader.VERSION);
    this.arenaHalf = this.f32[StaticHeader.ARENA_HALF] as number;
    this.wallCount = this.word(StaticHeader.WALL_COUNT);
    this.spawnCount = this.word(StaticHeader.SPAWN_COUNT);
    this.rangeCount = this.word(StaticHeader.RANGE_COUNT);
    this.wallAt = this.word(StaticHeader.WALL_OFFSET) >>> 2;
    this.rangeAt = this.word(StaticHeader.RANGE_OFFSET) >>> 2;
  }

  private word(i: number): number {
    return this.u32[i] as number;
  }

  /** Writes `[minX, minY, maxX, maxY]` of wall `i` into `out`. */
  wall(i: number, out: Float32Array): void {
    const at = this.wallAt + i * Wall.WORDS;
    out[0] = this.f32[at + Wall.MIN_X] as number;
    out[1] = this.f32[at + Wall.MIN_Y] as number;
    out[2] = this.f32[at + Wall.MAX_X] as number;
    out[3] = this.f32[at + Wall.MAX_Y] as number;
  }

  /** Writes `[kind, start, count]` of range `i` into `out`. */
  range(i: number, out: Uint32Array): void {
    const at = this.rangeAt + i * RangeDesc.WORDS;
    out[0] = this.word(at + RangeDesc.KIND);
    out[1] = this.word(at + RangeDesc.START);
    out[2] = this.word(at + RangeDesc.COUNT);
  }
}
