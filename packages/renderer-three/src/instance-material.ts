// TSL node material for one instance range (§8.7 shader rules, §10.1).
//
// Two pose/meta attribute pairs (0 and 1) stay bound; `prevIs1` says which pair holds the previous
// frame, so a ping-pong swap is a uniform flip instead of a geometry change.
import { MeshBasicNodeMaterial } from 'three/webgpu';
import {
  Fn,
  attribute,
  cos,
  float,
  floor,
  mix,
  normalLocal,
  positionGeometry,
  select,
  sin,
  uint,
  vec3,
} from 'three/tsl';
import type { UniformNode } from 'three/webgpu';
import { C } from '@repo/contract';

import { litSrgb } from './shading';

const TAU = Math.PI * 2;

export interface InstanceUniforms {
  /** Shared by every range: the frame's interpolation factor. */
  alpha: UniformNode<'float', number>;
  /** Per range: 1 when attribute pair 1 holds `prev`. */
  prevIs1: UniformNode<'float', number>;
}

export function makeInstanceMaterial(u: InstanceUniforms): MeshBasicNodeMaterial {
  const pose0 = attribute('aPose0', 'vec4');
  const pose1 = attribute('aPose1', 'vec4');
  const meta0 = attribute('aMeta0', 'uvec4');
  const meta1 = attribute('aMeta1', 'uvec4');
  const p1 = u.prevIs1.greaterThan(0.5);
  const prev = select(p1, pose1, pose0);
  const curr = select(p1, pose0, pose1);
  const metaPrev = select(p1, meta1, meta0);
  const metaCurr = select(p1, meta0, meta1);

  const flagsPrev = metaPrev.w;
  const flagsCurr = metaCurr.w;
  const sameGen = flagsPrev.shiftRight(uint(C.META_GEN_SHIFT)).equal(flagsCurr.shiftRight(uint(C.META_GEN_SHIFT)));
  const noTeleport = flagsCurr.bitAnd(uint(C.META_TELEPORT)).equal(uint(0));
  const a = select(sameGen.and(noTeleport), u.alpha, float(1));
  const visible = flagsCurr.bitAnd(uint(C.META_VISIBLE)).notEqual(uint(0));

  const material = new MeshBasicNodeMaterial();

  material.positionNode = Fn(() => {
    const pos = mix(prev.xyz, curr.xyz, a);
    const d = curr.w.sub(prev.w);
    // angleDiff = mod(d + PI, TAU) - PI, written with floor so GLSL and WGSL agree on negatives.
    const diff = d.sub(floor(d.add(Math.PI).div(TAU)).mul(TAU));
    const rot = prev.w.add(diff.mul(a));
    const c = cos(rot);
    const s = sin(rot);
    // Sim rotation is CCW around sim z = three +y: x' = x c + z s, z' = -x s + z c.
    const lp = positionGeometry;
    const scale = select(visible, float(1), float(0));
    const rotated = vec3(lp.x.mul(c).add(lp.z.mul(s)), lp.y, lp.x.negate().mul(s).add(lp.z.mul(c))).mul(scale);
    const ln = normalLocal;
    normalLocal.assign(vec3(ln.x.mul(c).add(ln.z.mul(s)), ln.y, ln.x.negate().mul(s).add(ln.z.mul(c))));
    // Sim (x, y, z) → three (x, z, -y).
    return vec3(pos.x, pos.z, pos.y.negate()).add(rotated);
  })();

  const tint = metaCurr.z;
  const ch = (shift: number) => float(tint.shiftRight(uint(shift)).bitAnd(uint(255))).div(255);
  material.colorNode = litSrgb(vec3(ch(24), ch(16), ch(8)).toVarying('vTint'));
  return material;
}
