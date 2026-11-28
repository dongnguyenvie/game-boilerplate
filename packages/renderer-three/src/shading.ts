// The scene's lighting, written into unlit materials.
//
// The result matches MeshLambertMaterial under one hemisphere and one directional light. three's own
// light system and its output colour pass are both switched off (see three-renderer.ts): they
// allocated about 7 KB per frame and the pass drew a second full-screen quad.
import { Color, SRGBColorSpace, Vector3, type Node } from 'three/webgpu';
import { dot, max, mix, normalWorld, uniform, vec3 } from 'three/tsl';

const HEMI_SKY = 0xdfe8ff;
const HEMI_GROUND = 0x3a3326;
const HEMI_INTENSITY = 1.6;
const SUN_COLOR = 0xffffff;
const SUN_INTENSITY = 1.6;
const SUN_DIR = new Vector3(30, 60, 20).normalize();

/** `albedo` is linear. Returns the sRGB colour to write to the canvas. */
export function litSrgb(albedo: Node<'vec3'>): Node<'vec3'> {
  const light = (hex: number, intensity: number) => uniform(new Color(hex).multiplyScalar(intensity));
  const n = normalWorld.normalize();
  const hemi = mix(light(HEMI_GROUND, HEMI_INTENSITY), light(HEMI_SKY, HEMI_INTENSITY), n.y.mul(0.5).add(0.5));
  const sun = light(SUN_COLOR, SUN_INTENSITY).mul(max(dot(n, vec3(SUN_DIR.x, SUN_DIR.y, SUN_DIR.z)), 0));
  const linear = albedo.mul(hemi.add(sun)).mul(1 / Math.PI);
  // The typings lose the node type here.
  return linear.workingToColorSpace(SRGBColorSpace) as unknown as Node<'vec3'>;
}
