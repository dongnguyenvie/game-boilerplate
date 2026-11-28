// Bounds how far the page can run ahead of the GPU. When the page submits faster than the GPU draws
// (no vsync), the commands pile up until a GL or WebGPU call blocks the main thread while the queue
// drains (measured: up to 0.8 s, docs/performance.md). So a draw leaves a marker, and while the GPU
// has not reached it, only `DRAWS_AHEAD` more draws are submitted; later ones are skipped, without
// blocking. A page whose GPU keeps up never skips.

/** Draws submitted after a marker that the GPU has not reached. */
const DRAWS_AHEAD = 2;

/** One point in the GPU's command stream at a time. */
interface Marker {
  /** Marks the end of the commands submitted so far. */
  set(): void;
  /** True while the GPU has not reached the marker. */
  pending(): boolean;
  dispose(): void;
}

class FenceMarker implements Marker {
  private fence: WebGLSync | null = null;

  constructor(private readonly gl: WebGL2RenderingContext) {}

  set(): void {
    const gl = this.gl;
    // WebGL cannot reuse a sync object.
    this.fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
    // Without a flush the fence may sit in the client's queue and never signal.
    gl.flush();
  }

  pending(): boolean {
    const gl = this.gl;
    if (!this.fence) return false;
    // The status only changes between tasks. A lost context reports null: never hold draws back for it.
    if (gl.getSyncParameter(this.fence, gl.SYNC_STATUS) === gl.UNSIGNALED) return true;
    this.dispose();
    return false;
  }

  dispose(): void {
    if (this.fence) this.gl.deleteSync(this.fence);
    this.fence = null;
  }
}

/** The one method used here of a `GPUQueue`. */
export interface SubmittedWork {
  onSubmittedWorkDone(): Promise<unknown>;
}

class SubmittedWorkMarker implements Marker {
  private busy = false;
  // Also on rejection: a lost device must not hold draws back.
  private readonly reached = (): void => {
    this.busy = false;
  };

  constructor(private readonly queue: SubmittedWork) {}

  set(): void {
    this.busy = true;
    void this.queue.onSubmittedWorkDone().then(this.reached, this.reached);
  }

  pending(): boolean {
    return this.busy;
  }

  dispose(): void {
    this.busy = false;
  }
}

export class GpuQueue {
  private ahead = 0;
  private marked = false;

  private constructor(private readonly marker: Marker) {}

  static webgl(gl: WebGL2RenderingContext): GpuQueue {
    return new GpuQueue(new FenceMarker(gl));
  }

  static webgpu(queue: SubmittedWork): GpuQueue {
    return new GpuQueue(new SubmittedWorkMarker(queue));
  }

  /** False when this draw must be skipped. */
  ready(): boolean {
    if (this.marked && !this.marker.pending()) this.marked = false;
    return !this.marked || this.ahead < DRAWS_AHEAD;
  }

  /** Call after the commands of each submitted draw. */
  drawn(): void {
    if (this.marked) {
      this.ahead++;
      return;
    }
    this.marker.set();
    this.marked = true;
    this.ahead = 0;
  }

  dispose(): void {
    this.marker.dispose();
    this.marked = false;
  }
}
