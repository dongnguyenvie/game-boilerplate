// RendererAdapter over PixiJS 8 (WebGL only; WebGPU is M8). Layer order is the scene order: static,
// decorations, projectiles, players.
import { Application, Container, WebGLRenderer, type RenderOptions } from 'pixi.js';
import { Kind, type FrameView, type StaticView } from '@repo/contract';
import type { CameraState, RenderStats, RendererAdapter, RendererOptions, ViewRect } from '@repo/engine';

import { makeAtlas, type Atlas } from './atlas';
import { Camera2d } from './camera-2d';
import { DrawCounter } from './draw-counter';
import { GpuQueue } from './gpu-queue';
import { InstanceUpload } from './instance-upload';
import { InstancedQuads, makeFrameUniforms } from './instanced-quads';
import { StaticLayer } from './static-layer';

const BACKGROUND = 0x1b2330;
/** Ground and walls, when draws are not counted. */
const STATIC_DRAWS = 2;

export class PixiRenderer implements RendererAdapter {
  private app: Application | null = null;
  private atlas: Atlas | null = null;
  /** Its own render group: a camera move updates one matrix, not the children. */
  private readonly world = new Container({ isRenderGroup: true });
  private readonly camera = new Camera2d(this.world);
  private readonly statics = new StaticLayer();
  private readonly instanceLayer = new Container();
  private readonly frameUniforms = makeFrameUniforms();
  private quads: InstancedQuads[] = [];
  private instances = 0;
  private counter: DrawCounter | null = null;
  private instanceUpload: InstanceUpload | null = null;
  private queue: GpuQueue | null = null;
  /** Reused so a frame allocates no render options. */
  private renderOptions: RenderOptions | null = null;
  private uploadMs = 0;
  private canvas: HTMLCanvasElement | null = null;
  private deviceLost: (() => void) | null = null;

  async init(canvas: HTMLCanvasElement, opts: RendererOptions): Promise<void> {
    const app = new Application();
    await app.init({
      canvas,
      preference: 'webgl',
      antialias: opts.antialias,
      resolution: opts.dpr,
      // The page's CSS sizes the canvas; autoDensity would pin it to inline px and stop resizes.
      autoDensity: false,
      autoStart: false,
      width: canvas.clientWidth || 1,
      height: canvas.clientHeight || 1,
      background: BACKGROUND,
      // Input comes from the engine: no Pixi hit testing.
      eventFeatures: { move: false, globalMove: false, click: false, wheel: false },
    });
    const renderer = app.renderer;
    if (!(renderer instanceof WebGLRenderer) || renderer.context.webGLVersion !== 2) {
      app.destroy();
      throw new Error('the 2D renderer needs WebGL2');
    }
    if (opts.debug) this.counter = new DrawCounter(renderer.gl as WebGL2RenderingContext);
    this.instanceUpload = new InstanceUpload(renderer);
    this.queue = new GpuQueue(renderer.gl as WebGL2RenderingContext);
    this.app = app;
    this.atlas = makeAtlas();
    this.world.addChild(this.statics.container, this.instanceLayer);
    app.stage.addChild(this.world);
    this.renderOptions = { container: app.stage };
    this.canvas = canvas;
    canvas.addEventListener('webglcontextlost', this.onContextLost);
    this.camera.resize(canvas.clientWidth, canvas.clientHeight);
  }

  applyStatic(view: StaticView): void {
    const atlas = this.atlas;
    if (!atlas) return;
    this.statics.build(view);
    this.disposeQuads();

    // Players and projectiles get a group each; the deco kinds are contiguous and share one draw.
    const w = new Uint32Array(3);
    let playerAt = 0;
    let playerCount = 0;
    let shotAt = 0;
    let shotCount = 0;
    let decoAt = Number.MAX_SAFE_INTEGER;
    let decoEnd = 0;
    for (let i = 0; i < view.rangeCount; i++) {
      view.range(i, w);
      const kind = w[0] as number;
      const start = w[1] as number;
      const count = w[2] as number;
      if (count === 0) continue;
      if (kind === Kind.Player) {
        playerAt = start;
        playerCount = count;
      } else if (kind === Kind.Projectile) {
        shotAt = start;
        shotCount = count;
      } else {
        decoAt = Math.min(decoAt, start);
        decoEnd = Math.max(decoEnd, start + count);
      }
    }
    this.addQuads(decoAt, decoEnd - decoAt, atlas);
    this.addQuads(shotAt, shotCount, atlas);
    this.addQuads(playerAt, playerCount, atlas);
  }

  private addQuads(start: number, count: number, atlas: Atlas): void {
    if (count <= 0) return;
    const q = new InstancedQuads(start, count, atlas, this.frameUniforms);
    this.quads.push(q);
    this.instances += count;
    this.instanceLayer.addChild(q.mesh);
  }

  private disposeQuads(): void {
    for (let i = 0; i < this.quads.length; i++) (this.quads[i] as InstancedQuads).dispose();
    this.quads = [];
    this.instances = 0;
  }

  draw(prev: FrameView, curr: FrameView, alpha: number): void {
    const app = this.app;
    const options = this.renderOptions;
    const upload = this.instanceUpload;
    const queue = this.queue;
    if (!app || !options || !upload || !queue) return;
    // Every group holds the same pair of frames, so the first one speaks for all.
    const uploads = this.quads.length > 0 && (this.quads[0] as InstancedQuads).stale(prev, curr);
    this.uploadMs = 0;
    // The GPU is behind: the canvas keeps its last image, and the next rAF tries again.
    if (!queue.ready()) return;
    const t0 = performance.now();
    for (let i = 0; i < this.quads.length; i++) (this.quads[i] as InstancedQuads).update(prev, curr, upload);
    this.uploadMs = performance.now() - t0;
    this.frameUniforms.uniforms.uAlpha = alpha;
    if (this.counter) this.counter.count = 0;
    app.renderer.render(options);
    queue.drawn(uploads);
  }

  resize(w: number, h: number, dpr: number): void {
    this.app?.renderer.resize(Math.max(1, w), Math.max(1, h), dpr);
    this.camera.resize(w, h);
  }

  setCamera(cam: Readonly<CameraState>): void {
    this.camera.set(cam);
  }

  viewRect(out: ViewRect): void {
    this.camera.viewRect(out);
  }

  screenToWorld(sx: number, sy: number, out: Float32Array): boolean {
    return this.camera.screenToWorld(sx, sy, out);
  }

  stats(out: RenderStats): void {
    if (!this.app) return;
    // Without ?debug this is the planned count. Triangles count the instanced quads only.
    out.drawCalls = this.counter ? this.counter.count : STATIC_DRAWS + this.quads.length;
    out.triangles = this.instances * 2;
    out.uploadMs = this.uploadMs;
    out.backend = 'webgl2';
  }

  onDeviceLost(cb: () => void): void {
    this.deviceLost = cb;
  }

  private readonly onContextLost = (): void => {
    this.deviceLost?.();
  };

  dispose(): void {
    const app = this.app;
    if (!app) return;
    this.canvas?.removeEventListener('webglcontextlost', this.onContextLost);
    this.disposeQuads();
    this.queue?.dispose();
    this.queue = null;
    this.instanceUpload = null;
    this.statics.clear();
    this.atlas?.texture.destroy(true);
    this.atlas = null;
    // The canvas belongs to the page.
    app.destroy({ removeView: false }, { children: true });
    this.app = null;
    this.renderOptions = null;
    this.counter = null;
  }
}
