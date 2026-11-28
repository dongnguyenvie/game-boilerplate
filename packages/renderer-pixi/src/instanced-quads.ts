// One instance group: a unit quad drawn `count` times, with two pose/meta attribute pairs and the
// upload policy of §8.7.
import { Buffer, BufferUsage, Geometry, GlProgram, Mesh, Shader, UniformGroup } from 'pixi.js';
import { FrameHeader, Meta, Pose, type FrameView } from '@repo/contract';

import type { Atlas } from './atlas';
import type { InstanceUpload } from './instance-upload';
import { FRAGMENT, KIND_SLOTS, VERTEX } from './shaders';

/** Shared by every group: the frame's interpolation factor. */
export type FrameUniforms = UniformGroup<{ uAlpha: { value: number; type: 'f32' } }>;

export function makeFrameUniforms(): FrameUniforms {
  return new UniformGroup({ uAlpha: { value: 1, type: 'f32' } });
}

interface ViewSubs {
  view: FrameView | null;
  pose: Float32Array;
  meta: Uint32Array;
}

/** Subarrays per frame view, made once per view (4 in tier A). */
const VIEW_CACHE = 6;
const BYTES = 4;

function instanceBuffer(data: Float32Array | Uint32Array): Buffer {
  return new Buffer({ data, usage: BufferUsage.VERTEX | BufferUsage.COPY_DST });
}

export class InstancedQuads {
  readonly mesh: Mesh<Geometry, Shader>;
  readonly start: number;
  readonly count: number;
  private readonly pose: [Buffer, Buffer];
  private readonly meta: [Buffer, Buffer];
  private readonly uniforms = new UniformGroup({ uPrevIs1: { value: 0, type: 'f32' } });
  /** Seq of the frame held by pair 0 / pair 1; -1 = none. */
  private readonly held = [-1, -1];
  private readonly subs: ViewSubs[] = [];
  private nextSub = 0;

  constructor(start: number, count: number, atlas: Atlas, frame: FrameUniforms) {
    this.start = start;
    this.count = count;
    const poseData = (): Float32Array => new Float32Array(count * Pose.WORDS);
    const metaData = (): Uint32Array => new Uint32Array(count * Meta.WORDS);
    this.pose = [instanceBuffer(poseData()), instanceBuffer(poseData())];
    this.meta = [instanceBuffer(metaData()), instanceBuffer(metaData())];
    // Pixi binds a `uint32x4` attribute of a `uvec4` input with vertexAttribIPointer: no bitcast needed.
    const pose = (buffer: Buffer) =>
      ({ buffer, format: 'float32x4', stride: Pose.WORDS * BYTES, offset: 0, instance: true }) as const;
    const meta = (buffer: Buffer) =>
      ({ buffer, format: 'uint32x4', stride: Meta.WORDS * BYTES, offset: 0, instance: true }) as const;
    const geometry = new Geometry({
      attributes: {
        aPosition: { buffer: new Float32Array([-0.5, -0.5, 0.5, -0.5, 0.5, 0.5, -0.5, 0.5]), format: 'float32x2' },
        aPose0: pose(this.pose[0]),
        aPose1: pose(this.pose[1]),
        aMeta0: meta(this.meta[0]),
        aMeta1: meta(this.meta[1]),
      },
      indexBuffer: new Uint16Array([0, 1, 2, 0, 2, 3]),
      instanceCount: count,
    });
    const shader = new Shader({
      glProgram: GlProgram.from({ vertex: VERTEX, fragment: FRAGMENT, name: 'instanced-quads' }),
      resources: {
        frameUniforms: frame,
        groupUniforms: this.uniforms,
        kindUniforms: new UniformGroup({
          uFrames: { value: atlas.frames, type: 'vec4<f32>', size: KIND_SLOTS },
          uSize: { value: atlas.sizes, type: 'vec2<f32>', size: KIND_SLOTS },
        }),
        uTexture: atlas.texture.source,
      },
    });
    this.mesh = new Mesh<Geometry, Shader>({ geometry, shader });
    for (let i = 0; i < VIEW_CACHE; i++) {
      this.subs.push({ view: null, pose: new Float32Array(0), meta: new Uint32Array(0) });
    }
  }

  private subsOf(view: FrameView): ViewSubs {
    for (let i = 0; i < VIEW_CACHE; i++) {
      const hit = this.subs[i] as ViewSubs;
      if (hit.view === view) return hit;
    }
    const s = this.subs[this.nextSub] as ViewSubs;
    this.nextSub = (this.nextSub + 1) % VIEW_CACHE;
    s.view = view;
    s.pose = view.pose.subarray(this.start * Pose.WORDS, (this.start + this.count) * Pose.WORDS);
    s.meta = view.meta.subarray(this.start * Meta.WORDS, (this.start + this.count) * Meta.WORDS);
    return s;
  }

  private upload(pair: number, view: FrameView, to: InstanceUpload): void {
    const s = this.subsOf(view);
    to.write(this.pose[pair] as Buffer, s.pose);
    to.write(this.meta[pair] as Buffer, s.meta);
    this.held[pair] = view.u32[FrameHeader.SEQ_BEGIN] as number;
  }

  /** Whether `update` would upload anything for this pair of frames. */
  stale(prev: FrameView, curr: FrameView): boolean {
    const prevPair = this.uniforms.uniforms.uPrevIs1 > 0.5 ? 1 : 0;
    return (
      this.held[prevPair] !== prev.u32[FrameHeader.SEQ_BEGIN] ||
      this.held[1 - prevPair] !== curr.u32[FrameHeader.SEQ_BEGIN]
    );
  }

  /** Uploads what changed since the last frame. */
  update(prev: FrameView, curr: FrameView, to: InstanceUpload): void {
    if (!this.stale(prev, curr)) return;
    const ps = prev.u32[FrameHeader.SEQ_BEGIN] as number;
    const u = this.uniforms.uniforms;
    const prevPair = u.uPrevIs1 > 0.5 ? 1 : 0;
    const currPair = 1 - prevPair;
    if (this.held[currPair] === ps) {
      // The usual one-tick advance: last curr becomes prev, upload only the new curr.
      u.uPrevIs1 = currPair;
      this.upload(prevPair, curr, to);
      return;
    }
    this.upload(0, prev, to);
    this.upload(1, curr, to);
    u.uPrevIs1 = 0;
  }

  dispose(): void {
    const { geometry, shader } = this.mesh;
    this.mesh.destroy();
    geometry.destroy(true);
    // The GlProgram is cached and shared by every group.
    shader?.destroy();
  }
}
