/**
 * Hardware-accelerated WebGL2 fullscreen RGBA8 texture blit for offscreen native renderer frames,
 * avoiding 2D Canvas `putImageData` CPU swizzle/premultiply stalls on 1440p/4K HiDPI viewports.
 * Falls back transparently to 2D `putImageData` when WebGL2 is unavailable (e.g. jsdom tests).
 */

interface GlBlitState {
  readonly gl: WebGL2RenderingContext;
  readonly program: WebGLProgram;
  readonly texture: WebGLTexture;
  readonly vao: WebGLVertexArrayObject | null;
  texWidth: number;
  texHeight: number;
}

const VERT_SRC = `#version 300 es
precision mediump float;
out vec2 vUv;
void main() {
  vec2 pos = vec2(
    (gl_VertexID == 1) ? 3.0 : -1.0,
    (gl_VertexID == 2) ? 3.0 : -1.0
  );
  // Flip V in shader so tightly-packed top-down RGBA8 uploads require zero CPU row flip.
  vUv = vec2(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
  gl_Position = vec4(pos, 0.0, 1.0);
}
`;

const FRAG_SRC = `#version 300 es
precision mediump float;
uniform sampler2D uFrame;
in vec2 vUv;
out vec4 fragColor;
void main() {
  fragColor = vec4(texture(uFrame, vUv).rgb, 1.0);
}
`;

const glBlitCache = new WeakMap<HTMLCanvasElement, GlBlitState | null>();

function compileShader(
  gl: WebGL2RenderingContext,
  type: number,
  src: string,
): WebGLShader | null {
  const shader = gl.createShader(type);
  if (shader === null) return null;
  gl.shaderSource(shader, src);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

function getOrCreateGlBlit(canvas: HTMLCanvasElement): GlBlitState | null {
  const cached = glBlitCache.get(canvas);
  if (cached !== undefined) {
    if (cached !== null && cached.gl.isContextLost()) {
      glBlitCache.delete(canvas);
    } else {
      return cached;
    }
  }

  let gl: WebGL2RenderingContext | null = null;
  try {
    gl = canvas.getContext('webgl2', {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      preserveDrawingBuffer: false,
      powerPreference: 'high-performance',
    });
  } catch {
    gl = null;
  }
  if (
    gl === null ||
    typeof gl.createShader !== 'function' ||
    typeof gl.texSubImage2D !== 'function'
  ) {
    glBlitCache.set(canvas, null);
    return null;
  }

  const vs = compileShader(gl, gl.VERTEX_SHADER, VERT_SRC);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, FRAG_SRC);
  if (vs === null || fs === null) {
    if (vs !== null) gl.deleteShader(vs);
    if (fs !== null) gl.deleteShader(fs);
    glBlitCache.set(canvas, null);
    return null;
  }

  const program = gl.createProgram();
  const texture = gl.createTexture();
  if (program === null || texture === null) {
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    if (program !== null) gl.deleteProgram(program);
    if (texture !== null) gl.deleteTexture(texture);
    glBlitCache.set(canvas, null);
    return null;
  }

  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    gl.deleteProgram(program);
    gl.deleteTexture(texture);
    glBlitCache.set(canvas, null);
    return null;
  }

  const vao = gl.createVertexArray();
  gl.bindVertexArray(vao);
  gl.useProgram(program);
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  const uniformLoc = gl.getUniformLocation(program, 'uFrame');
  if (uniformLoc !== null) {
    gl.uniform1i(uniformLoc, 0);
  }

  const state: GlBlitState = {
    gl,
    program,
    texture,
    vao,
    texWidth: 0,
    texHeight: 0,
  };
  glBlitCache.set(canvas, state);
  return state;
}

/**
 * Presents a tightly-packed `[width_u32_le, height_u32_le, ...rgba8]` native frame packet
 * onto `canvas`, preferring WebGL2 `texSubImage2D` and falling back to 2D `putImageData`.
 */
export function blitFramePacketToCanvas(canvas: HTMLCanvasElement, buffer: ArrayBuffer): boolean {
  if (buffer.byteLength < 8) return false;
  const header = new Uint32Array(buffer, 0, 2);
  const width = header[0] ?? 0;
  const height = header[1] ?? 0;
  if (width < 2 || height < 2 || buffer.byteLength < 8 + width * height * 4) return false;

  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;

  const glState = getOrCreateGlBlit(canvas);
  if (glState !== null) {
    const { gl } = glState;
    const pixels = new Uint8Array(buffer, 8, width * height * 4);
    gl.viewport(0, 0, width, height);
    gl.bindTexture(gl.TEXTURE_2D, glState.texture);
    if (glState.texWidth !== width || glState.texHeight !== height) {
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      glState.texWidth = width;
      glState.texHeight = height;
    } else {
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    }
    gl.bindVertexArray(glState.vao);
    gl.useProgram(glState.program);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    return true;
  }

  const ctx = canvas.getContext('2d', { alpha: false });
  if (ctx === null) return false;
  const pixels = new Uint8ClampedArray(buffer, 8, width * height * 4);
  ctx.putImageData(new ImageData(pixels, width, height), 0, 0);
  return true;
}
