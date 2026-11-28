// RendererAdapter over three.js WebGPURenderer (WebGPU, or WebGL2 with forceWebGL).
import { Color, LinearSRGBColorSpace, Scene, WebGPURenderer } from 'three/webgpu';
import { renderGroup, uniform } from 'three/tsl';
import type { FrameView, StaticView } from '@repo/contract';
import type { CameraState, RenderStats, RendererAdapter, RendererOptions, ViewRect } from '@repo/engine';

import { CLEAR_HEX, chooseWebGPU } from './backend-select';
import { CameraRig } from './camera-rig';
import { geometryFor } from './geometries';
import { GpuQueue, type SubmittedWork } from './gpu-queue';
import { InstancedRange } from './instanced-range';
import { StaticScene } from './static-scene';

export class ThreeRenderer implements RendererAdapter {
  private renderer: WebGPURenderer | null = null;
  private readonly scene = new Scene();
  private readonly rig = new CameraRig();
  private readonly statics = new StaticScene();
  // One buffer per render for all ranges. As an object uniform, each range uploaded its own copy.
  private readonly alpha = uniform(1).setGroup(renderGroup);
  private ranges: InstancedRange[] = [];
  private readonly rangeWords = new Uint32Array(3);
  private uploadMs = 0;
  private queue: GpuQueue | null = null;
  private deviceLost: (() => void) | null = null;

  async init(canvas: HTMLCanvasElement, opts: RendererOptions): Promise<void> {
    const webgpu = await chooseWebGPU(opts.backend, opts.antialias);
    const renderer = new WebGPURenderer({ canvas, antialias: opts.antialias, forceWebGL: !webgpu });
    await renderer.init();
    renderer.setPixelRatio(opts.dpr);
    renderer.setSize(canvas.clientWidth || 1, canvas.clientHeight || 1, false);
    renderer.onDeviceLost = () => this.deviceLost?.();
    // three's internal rAF would zero the counters between our draw and stats(); reset per draw instead.
    renderer.info.autoReset = false;
    this.renderer = renderer;
    // The backend's context or device is not in three's types.
    const backend = renderer.backend as { gl?: WebGL2RenderingContext; device?: { queue: SubmittedWork } };
    this.queue = backend.device ? GpuQueue.webgpu(backend.device.queue) : GpuQueue.webgl(backend.gl!);
    this.rig.resize(canvas.clientWidth, canvas.clientHeight);

    // Render straight to the canvas. With an sRGB output three renders into a float target and then
    // draws a full-screen quad to convert it, so the materials write sRGB themselves (shading.ts).
    renderer.outputColorSpace = LinearSRGBColorSpace;
    // Not converted for the same reason: the hex is taken as the bytes to write.
    renderer.setClearColor(new Color().setHex(CLEAR_HEX, LinearSRGBColorSpace), 1);
    // No lights in the scene (shading.ts), so three can skip the per-render lights cache key.
    renderer.lighting.enabled = false;
    // Opaque meshes only. Draw order is the order of scene.add.
    renderer.sortObjects = false;
  }

  applyStatic(view: StaticView): void {
    this.statics.build(view);
    for (const r of this.ranges) {
      this.scene.remove(r.mesh);
      r.dispose();
    }
    this.ranges = [];
    const w = this.rangeWords;
    for (let i = 0; i < view.rangeCount; i++) {
      view.range(i, w);
      const count = w[2] as number;
      if (count === 0) continue;
      const kind = w[0] as number;
      const r = new InstancedRange(kind, w[1] as number, count, geometryFor(kind), this.alpha);
      this.ranges.push(r);
      this.scene.add(r.mesh);
    }
    // Last, so the ground is depth-tested away behind the instances already drawn.
    this.scene.add(this.statics.group);
  }

  draw(prev: FrameView, curr: FrameView, alpha: number): void {
    const renderer = this.renderer;
    const queue = this.queue;
    if (!renderer || !queue) return;
    this.uploadMs = 0;
    // The GPU is behind: skip this draw rather than block on it later.
    if (!queue.ready()) return;
    const t0 = performance.now();
    for (let i = 0; i < this.ranges.length; i++) (this.ranges[i] as InstancedRange).update(prev, curr);
    this.uploadMs = performance.now() - t0;
    this.alpha.value = alpha;
    renderer.info.reset();
    renderer.render(this.scene, this.rig.camera);
    queue.drawn();
  }

  resize(w: number, h: number, dpr: number): void {
    this.renderer?.setPixelRatio(dpr);
    this.renderer?.setSize(w, h, false);
    this.rig.resize(w, h);
  }

  setCamera(cam: Readonly<CameraState>): void {
    this.rig.set(cam);
  }

  viewRect(out: ViewRect): void {
    this.rig.viewRect(out);
  }

  screenToWorld(sx: number, sy: number, out: Float32Array): boolean {
    return this.rig.screenToWorld(sx, sy, out);
  }

  stats(out: RenderStats): void {
    const r = this.renderer;
    if (!r) return;
    out.drawCalls = r.info.render.drawCalls;
    out.triangles = r.info.render.triangles;
    out.uploadMs = this.uploadMs;
    out.backend = (r.backend as { isWebGPUBackend?: boolean }).isWebGPUBackend ? 'webgpu' : 'webgl2';
  }

  onDeviceLost(cb: () => void): void {
    this.deviceLost = cb;
  }

  dispose(): void {
    for (const r of this.ranges) r.dispose();
    this.ranges = [];
    this.statics.clear();
    this.queue?.dispose();
    this.queue = null;
    this.renderer?.dispose();
    this.renderer = null;
  }
}
