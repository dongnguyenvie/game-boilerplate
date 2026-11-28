// Debug only: counts GL draw calls by wrapping the two indexed draw entry points Pixi uses.
export class DrawCounter {
  count = 0;

  constructor(gl: WebGL2RenderingContext) {
    const elements = gl.drawElements.bind(gl);
    const instanced = gl.drawElementsInstanced.bind(gl);
    gl.drawElements = (mode, count, type, offset) => {
      this.count++;
      elements(mode, count, type, offset);
    };
    gl.drawElementsInstanced = (mode, count, type, offset, instances) => {
      this.count++;
      instanced(mode, count, type, offset, instances);
    };
  }
}
