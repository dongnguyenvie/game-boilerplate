// One instance range: a mesh over InstancedBufferGeometry with two pose/meta attribute pairs and the
// upload policy of §8.7.
import {
  InstancedBufferAttribute,
  InstancedBufferGeometry,
  IntType,
  Mesh,
  StreamDrawUsage,
  type BufferGeometry,
} from 'three/webgpu';
import { uniform } from 'three/tsl';
import { FrameHeader, Meta, Pose, type FrameView } from '@repo/contract';

import { makeInstanceMaterial, type InstanceUniforms } from './instance-material';

interface ViewSubs {
  view: FrameView | null;
  pose: Float32Array;
  meta: Uint32Array;
}

/** Subarrays per frame view, made once per view (4 in tier A). */
const VIEW_CACHE = 6;

export class InstancedRange {
  readonly mesh: Mesh;
  readonly kind: number;
  readonly start: number;
  readonly count: number;
  private readonly pose: [InstancedBufferAttribute, InstancedBufferAttribute];
  private readonly meta: [InstancedBufferAttribute, InstancedBufferAttribute];
  private readonly uniforms: InstanceUniforms;
  /** Seq of the frame held by pair 0 / pair 1; -1 = none. */
  private readonly held = [-1, -1];
  private readonly subs: ViewSubs[] = [];
  private nextSub = 0;

  constructor(kind: number, start: number, count: number, base: BufferGeometry, alpha: InstanceUniforms['alpha']) {
    this.kind = kind;
    this.start = start;
    this.count = count;
    const geo = new InstancedBufferGeometry();
    geo.setAttribute('position', base.getAttribute('position'));
    geo.setAttribute('normal', base.getAttribute('normal'));
    if (base.index) geo.setIndex(base.index);
    geo.instanceCount = count;
    // Not DynamicDrawUsage: three re-uploads such an attribute on every render, changed or not.
    const poseAttr = (): InstancedBufferAttribute =>
      new InstancedBufferAttribute(new Float32Array(count * Pose.WORDS), Pose.WORDS).setUsage(StreamDrawUsage);
    const metaAttr = (): InstancedBufferAttribute => {
      const a = new InstancedBufferAttribute(new Uint32Array(count * Meta.WORDS), Meta.WORDS).setUsage(StreamDrawUsage);
      a.gpuType = IntType;
      return a;
    };
    this.pose = [poseAttr(), poseAttr()];
    this.meta = [metaAttr(), metaAttr()];
    geo.setAttribute('aPose0', this.pose[0]);
    geo.setAttribute('aPose1', this.pose[1]);
    geo.setAttribute('aMeta0', this.meta[0]);
    geo.setAttribute('aMeta1', this.meta[1]);
    this.uniforms = { alpha, prevIs1: uniform(0) };
    this.mesh = new Mesh(geo, makeInstanceMaterial(this.uniforms));
    this.mesh.frustumCulled = false;
    this.mesh.matrixAutoUpdate = false;
    for (let i = 0; i < VIEW_CACHE; i++) {
      this.subs.push({ view: null, pose: new Float32Array(0), meta: new Uint32Array(0) });
    }
  }

  private subsOf(view: FrameView): ViewSubs {
    // Indexed: an iterator here was allocated on every upload (T8 heap profile).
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

  private upload(pair: number, view: FrameView): void {
    const s = this.subsOf(view);
    const p = this.pose[pair] as InstancedBufferAttribute;
    const m = this.meta[pair] as InstancedBufferAttribute;
    (p.array as Float32Array).set(s.pose);
    (m.array as Uint32Array).set(s.meta);
    p.needsUpdate = true;
    m.needsUpdate = true;
    this.held[pair] = view.u32[FrameHeader.SEQ_BEGIN] as number;
  }

  /** Uploads what changed since the last frame. Returns true when anything was uploaded. */
  update(prev: FrameView, curr: FrameView): boolean {
    const ps = prev.u32[FrameHeader.SEQ_BEGIN] as number;
    const cs = curr.u32[FrameHeader.SEQ_BEGIN] as number;
    const u = this.uniforms.prevIs1;
    const prevPair = u.value > 0.5 ? 1 : 0;
    const currPair = 1 - prevPair;
    if (this.held[prevPair] === ps && this.held[currPair] === cs) return false;
    if (this.held[currPair] === ps) {
      // The usual one-tick advance: last curr becomes prev, upload only the new curr.
      u.value = currPair;
      this.upload(prevPair, curr);
      return true;
    }
    this.upload(0, prev);
    this.upload(1, curr);
    u.value = 0;
    return true;
  }

  dispose(): void {
    this.mesh.geometry.dispose();
    (this.mesh.material as { dispose(): void }).dispose();
  }
}
