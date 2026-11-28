// GLSL ES 3.00 for one instanced quad group (§8.7 shader rules, §10.2). WebGL only; a GpuProgram is M8.
//
// Two pose/meta attribute pairs (0 and 1) stay bound; `uPrevIs1` says which pair holds the previous
// frame, so a ping-pong swap is a uniform flip instead of a new vertex array.
import { C } from '@repo/contract';

/** Length of `uFrames` and `uSize`, indexed by Kind. */
export const KIND_SLOTS = 8;

export const VERTEX = `#version 300 es
in vec2 aPosition;
in vec4 aPose0;
in vec4 aPose1;
in uvec4 aMeta0;
in uvec4 aMeta1;

uniform mat3 uProjectionMatrix;
uniform mat3 uWorldTransformMatrix;
uniform mat3 uTransformMatrix;

uniform float uAlpha;
uniform float uPrevIs1;
uniform vec4 uFrames[${KIND_SLOTS}];
uniform vec2 uSize[${KIND_SLOTS}];

out vec2 vUv;
out vec4 vTint;

const float PI = 3.141592653589793;
const float TAU = 6.283185307179586;

void main() {
  bool p1 = uPrevIs1 > 0.5;
  // meta = (kind, anim, tint, flags)
  uvec4 metaCurr = p1 ? aMeta0 : aMeta1;
  if ((metaCurr.w & ${C.META_VISIBLE}u) == 0u) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    vUv = vec2(0.0);
    vTint = vec4(0.0);
    return;
  }
  uvec4 metaPrev = p1 ? aMeta1 : aMeta0;
  vec4 prevPose = p1 ? aPose1 : aPose0;
  vec4 currPose = p1 ? aPose0 : aPose1;
  bool blend = (metaPrev.w >> ${C.META_GEN_SHIFT}u) == (metaCurr.w >> ${C.META_GEN_SHIFT}u)
    && (metaCurr.w & ${C.META_TELEPORT}u) == 0u;
  float a = blend ? uAlpha : 1.0;

  vec2 pos = mix(prevPose.xy, currPose.xy, a);
  float diff = mod(currPose.w - prevPose.w + PI, TAU) - PI;
  float rot = prevPose.w + diff * a;
  float c = cos(rot);
  float s = sin(rot);

  int kind = int(min(metaCurr.x, ${KIND_SLOTS - 1}u));
  vec2 local = aPosition * uSize[kind];
  vec2 world = pos + mat2(c, s, -s, c) * local;
  vec3 clip = uProjectionMatrix * uWorldTransformMatrix * uTransformMatrix * vec3(world, 1.0);
  gl_Position = vec4(clip.xy, 0.0, 1.0);

  // Sim y is up, atlas v is down.
  vec4 frame = uFrames[kind];
  vUv = frame.xy + vec2(aPosition.x + 0.5, 0.5 - aPosition.y) * frame.zw;

  uint tint = metaCurr.z; // 0xRRGGBBAA
  vec4 rgba = vec4(uvec4(tint >> 24u, tint >> 16u, tint >> 8u, tint) & 255u) / 255.0;
  vTint = vec4(rgba.rgb * rgba.a, rgba.a); // premultiplied, like the atlas
}
`;

export const FRAGMENT = `#version 300 es
in vec2 vUv;
in vec4 vTint;
uniform sampler2D uTexture;
out vec4 finalColor;

void main() {
  finalColor = texture(uTexture, vUv) * vTint;
}
`;
