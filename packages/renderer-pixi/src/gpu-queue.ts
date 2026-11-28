// Bounds how far the page can run ahead of the GPU. A tick's upload is ~1.6 MB; when the page submits
// faster than the GPU draws, the commands pile up until a `bufferSubData` blocks the main thread while
// the queue drains (measured: up to ~1 s, docs/performance.md). So a draw that uploaded leaves a fence,
// and while the GPU has not reached it, only `DRAWS_AHEAD` more draws are submitted; later ones are
// skipped, without blocking. A page whose GPU keeps up never skips.

/** Draws submitted after a fence that the GPU has not reached. */
const DRAWS_AHEAD = 2;

export class GpuQueue {
  private fence: WebGLSync | null = null;
  private ahead = 0;

  constructor(private readonly gl: WebGL2RenderingContext) {}

  /** False when this draw must be skipped. */
  ready(): boolean {
    const fence = this.fence;
    if (!fence) return true;
    const gl = this.gl;
    // The status only changes between tasks. A lost context reports null: never hold draws back for it.
    if (gl.getSyncParameter(fence, gl.SYNC_STATUS) !== gl.UNSIGNALED) {
      gl.deleteSync(fence);
      this.fence = null;
      return true;
    }
    return this.ahead < DRAWS_AHEAD;
  }

  /** Call after the commands of each submitted draw. */
  drawn(uploaded: boolean): void {
    if (this.fence) {
      this.ahead++;
      return;
    }
    if (!uploaded) return;
    const gl = this.gl;
    // The one allocation: WebGL cannot reuse a sync object.
    this.fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
    this.ahead = 0;
    // Without a flush the fence may sit in the client's queue and never signal.
    gl.flush();
  }

  dispose(): void {
    if (this.fence) this.gl.deleteSync(this.fence);
    this.fence = null;
  }
}
