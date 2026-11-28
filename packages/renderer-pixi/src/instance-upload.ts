// Writes frame-view blocks into the GL buffers behind Pixi's `Buffer`s with one `bufferSubData` each
// (§8.7), from the slot's own memory: no staging copy, which doubled the bytes the main thread moved.
// The `Buffer`s keep their initial arrays and are never `update()`d.
import type { Buffer, WebGLRenderer } from 'pixi.js';

/** Whether the browser takes a view of shared memory in `bufferSubData` (WebGL2 allows it). */
export function acceptsSharedViews(gl: WebGL2RenderingContext): boolean {
  if (typeof SharedArrayBuffer !== 'function') return true;
  const buffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.bufferData(gl.ARRAY_BUFFER, 16, gl.DYNAMIC_DRAW);
  gl.getError();
  let ok: boolean;
  try {
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, new Float32Array(new SharedArrayBuffer(16)));
    ok = gl.getError() === gl.NO_ERROR;
  } catch {
    ok = false;
  }
  gl.bindBuffer(gl.ARRAY_BUFFER, null);
  gl.deleteBuffer(buffer);
  return ok;
}

export class InstanceUpload {
  private readonly gl: WebGL2RenderingContext;
  private readonly direct: boolean;

  constructor(private readonly renderer: WebGLRenderer) {
    this.gl = renderer.gl as WebGL2RenderingContext;
    this.direct = acceptsSharedViews(this.gl);
  }

  write(target: Buffer, data: Float32Array | Uint32Array): void {
    // Creates and fills the GL buffer on first use; afterwards it only looks it up.
    const glBuffer = this.renderer.buffer.updateBuffer(target);
    const gl = this.gl;
    // ARRAY_BUFFER is not vertex-array state, and Pixi does not cache this binding.
    gl.bindBuffer(gl.ARRAY_BUFFER, glBuffer.buffer);
    if (this.direct) {
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, data);
      return;
    }
    // The fallback of §8.7: through the buffer's own array, which has the same element type.
    const staging = target.data as Float32Array | Uint32Array;
    staging.set(data);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, staging);
  }
}
