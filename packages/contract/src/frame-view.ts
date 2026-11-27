import {
  FINGERPRINT_HI,
  FINGERPRINT_LO,
  FrameHeader,
  Meta,
  PlayerStats,
  Pose,
  RENDER_CONTRACT_VERSION,
  StatsHead,
} from './gen/layout';

/** The wasm build and this TypeScript were generated from different contracts. */
export class ContractMismatch extends Error {
  readonly wasm: { version: number; lo: number; hi: number };

  constructor(wasm: { version: number; lo: number; hi: number }) {
    super(
      `render contract mismatch: wasm has version ${wasm.version} (${hex64(wasm.lo, wasm.hi)}), ` +
        `TypeScript has version ${RENDER_CONTRACT_VERSION} (${hex64(FINGERPRINT_LO, FINGERPRINT_HI)}). ` +
        'Run pnpm generate.',
    );
    this.name = 'ContractMismatch';
    this.wasm = wasm;
  }
}

function hex64(lo: number, hi: number): string {
  return `0x${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
}

/**
 * Read-only view of one snapshot slot. Made once per slot (or per tier-B buffer) at init, never per
 * frame. The slot header must already be filled: the block offsets and the capacity are read from it.
 */
export class FrameView {
  /** The whole slot. */
  readonly u32: Uint32Array;
  /** The same bytes as `u32`. */
  readonly f32: Float32Array;
  /** `instanceCap * 4` floats. */
  readonly pose: Float32Array;
  /** `instanceCap * 4` words. */
  readonly meta: Uint32Array;
  readonly instanceCap: number;
  /** Of the slot in its buffer. */
  readonly byteOffset: number;
  private readonly statsAt: number;

  constructor(buffer: ArrayBufferLike, byteOffset: number, slotBytes: number) {
    this.byteOffset = byteOffset;
    this.u32 = new Uint32Array(buffer, byteOffset, slotBytes >>> 2);
    this.f32 = new Float32Array(buffer, byteOffset, slotBytes >>> 2);
    this.instanceCap = this.word(FrameHeader.INSTANCE_CAP);
    const poseAt = this.word(FrameHeader.POSE_OFFSET) >>> 2;
    const metaAt = this.word(FrameHeader.META_OFFSET) >>> 2;
    this.pose = this.f32.subarray(poseAt, poseAt + this.instanceCap * Pose.WORDS);
    this.meta = this.u32.subarray(metaAt, metaAt + this.instanceCap * Meta.WORDS);
    this.statsAt = this.word(FrameHeader.STATS_OFFSET) >>> 2;
  }

  private word(i: number): number {
    return this.u32[i] as number;
  }

  get tick(): number {
    return this.word(FrameHeader.TICK);
  }

  get flags(): number {
    return this.word(FrameHeader.FLAGS);
  }

  get staticVersion(): number {
    return this.word(FrameHeader.STATIC_VERSION);
  }

  get visibleCount(): number {
    return this.word(FrameHeader.VISIBLE_COUNT);
  }

  /** Word `i` of `StatsHead`. */
  statsHeadWord(i: number): number {
    return this.word(this.statsAt + i);
  }

  /** Word `word` of `PlayerStats[p]`. */
  player(p: number, word: number): number {
    return this.word(this.statsAt + StatsHead.WORDS + p * PlayerStats.WORDS + word);
  }

  /** Throws `ContractMismatch`. Called once per slot at init and on the first frame. */
  assertContract(): void {
    const version = this.word(FrameHeader.CONTRACT_VERSION);
    const lo = this.word(FrameHeader.FINGERPRINT_LO);
    const hi = this.word(FrameHeader.FINGERPRINT_HI);
    if (version !== RENDER_CONTRACT_VERSION || lo !== FINGERPRINT_LO >>> 0 || hi !== FINGERPRINT_HI >>> 0) {
      throw new ContractMismatch({ version, lo, hi });
    }
  }
}
