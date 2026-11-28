// Which backend the 3D renderer uses. WebGPU must prove itself first: on an iPhone (WebKit, iOS 26)
// the match ran but the 3D view showed only the clear colour, with WebGPU the suspect. A canvas that
// once had a `webgpu` context can never give a `webgl2` one, so the proof runs on a scratch canvas,
// before the page's canvas is touched.
import {
  Color,
  LinearSRGBColorSpace,
  Mesh,
  PerspectiveCamera,
  PlaneGeometry,
  Scene,
  WebGPURenderer,
} from 'three/webgpu';
import { uniform } from 'three/tsl';
import { Kind } from '@repo/contract';
import type { RendererOptions } from '@repo/engine';

import { geometryFor } from './geometries';
import { InstancedRange } from './instanced-range';
import { staticMaterial } from './static-scene';

export const CLEAR_HEX = 0x1b2330;
const PROBE_SIZE = 32;
/** A probe that hangs (a device that never resolves) counts as failed. */
const PROBE_TIMEOUT_MS = 4000;

/**
 * All iOS browsers run on WebKit and report Apple as the vendor, as desktop Safari does. WebKit
 * starts on WebGL2: the cause of the blank 3D view on iOS 26 is not confirmed (no device or WebKit
 * build with WebGPU to test on). `?backend=webgpu` still asks for WebGPU (and still has to pass the
 * probe).
 */
function isWebKit(): boolean {
  return navigator.vendor === 'Apple Computer, Inc.';
}

/** True to start WebGPU; false for WebGL2. Warns when WebGPU was tried and failed. */
export async function chooseWebGPU(requested: RendererOptions['backend'], antialias: boolean): Promise<boolean> {
  if (requested === 'webgl2' || (requested !== 'webgpu' && isWebKit())) return false;
  // Without WebGPU three would fall back by itself; deciding here keeps one path.
  if (!('gpu' in navigator)) return false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const failure = await Promise.race([
    probe(antialias).catch((e: unknown) => (e instanceof Error ? e.message : String(e))),
    new Promise<string>((r) => (timer = setTimeout(() => r('the test frame timed out'), PROBE_TIMEOUT_MS))),
  ]);
  clearTimeout(timer);
  if (failure === null) return true;
  console.warn(`3D: WebGPU is not usable here (${failure}); using WebGL2`);
  return false;
}

/**
 * Draws one test frame with the game's two materials (a ground plane in view, one hidden instance)
 * and reads it back. Returns why WebGPU failed, or null when the ground was drawn without a GPU error.
 */
async function probe(antialias: boolean): Promise<string | null> {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = PROBE_SIZE;
  const renderer = new WebGPURenderer({ canvas, antialias });
  const scene = new Scene();
  const ground = new Mesh(new PlaneGeometry(10, 10), staticMaterial(0x3b4a3a));
  ground.rotation.x = -Math.PI / 2;
  ground.frustumCulled = false;
  const alpha = uniform(1);
  const range = new InstancedRange(Kind.Player, 0, 1, geometryFor(Kind.Player), alpha);
  try {
    await renderer.init();
    const backend = renderer.backend as { isWebGPUBackend?: boolean; device?: GpuDevice };
    const device = backend.device;
    if (!backend.isWebGPUBackend || !device) return 'no WebGPU adapter';
    renderer.setSize(PROBE_SIZE, PROBE_SIZE, false);
    renderer.outputColorSpace = LinearSRGBColorSpace;
    renderer.setClearColor(new Color().setHex(CLEAR_HEX, LinearSRGBColorSpace), 1);
    renderer.lighting.enabled = false;
    scene.add(range.mesh, ground);
    const camera = new PerspectiveCamera(50, 1, 0.1, 100);
    camera.position.set(0, 3, 0);
    camera.rotation.x = -Math.PI / 2;

    device.pushErrorScope('validation');
    device.pushErrorScope('internal');
    renderer.render(scene, camera);
    // Read in the same task as the render, before the browser takes the canvas's texture back.
    const copy = document.createElement('canvas');
    copy.width = copy.height = PROBE_SIZE;
    const g = copy.getContext('2d', { willReadFrequently: true });
    if (!g) return 'no 2D context to read the test frame';
    g.drawImage(canvas, 0, 0);
    const [r, gr, b, a] = g.getImageData(PROBE_SIZE / 2, PROBE_SIZE / 2, 1, 1).data;
    const internal = await device.popErrorScope();
    const validation = await device.popErrorScope();
    const error = validation ?? internal;
    if (error) return error.message;
    const near = (v: number | undefined, to: number): boolean => Math.abs((v ?? 0) - to) <= 4;
    const blank = a === 0 || (near(r, CLEAR_HEX >> 16) && near(gr, (CLEAR_HEX >> 8) & 255) && near(b, CLEAR_HEX & 255));
    return blank ? 'the test frame came out blank' : null;
  } finally {
    range.dispose();
    ground.geometry.dispose();
    ground.material.dispose();
    renderer.dispose();
  }
}

/** The part of `GPUDevice` used here (three's types do not expose the device). */
interface GpuDevice {
  pushErrorScope(filter: 'validation' | 'internal'): void;
  popErrorScope(): Promise<{ message: string } | null>;
}
