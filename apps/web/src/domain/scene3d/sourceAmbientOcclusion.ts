import {
  BufferGeometry, Float32BufferAttribute, GLSL3, Mesh, NearestFilter, NoBlending,
  OrthographicCamera, RawShaderMaterial, Scene, Vector2, Vector4, WebGLRenderTarget,
  type DepthTexture, type PerspectiveCamera, type Texture, type WebGLRenderer,
} from 'three';

const skyDepth = 0.9999;
const radius = 24; // Source units
const sampleCount = 9;
const spiral = Array.from({ length: sampleCount }, (_, i) => {
  const angle = i * 2.39996323; // golden angle
  const distance = (i + 0.5) / sampleCount;
  return `vec2(${(Math.cos(angle) * distance).toFixed(8)}, ${(Math.sin(angle) * distance).toFixed(8)})`;
}).join(', ');

const depthFunctions = `
float viewDepth(float depth, vec2 projection) {
  return projection.x / (1.0 - projection.y * depth);
}
// Logarithmic storage gives the RGBA8 buffer enough relative precision at both
// weapon and map distances. R is visibility, GB is packed view depth, A is validity.
float depthKey(float z) {
  return clamp(log2(z) * (1.0 / 48.0) + 0.5, 0.0, 1.0);
}
float unpackDepthKey(vec2 packedDepth) {
  return dot(packedDepth, vec2(1.0, 1.0 / 255.0));
}
float depthWeight(vec4 sampleValue, float centerKey) {
  float delta = abs(unpackDepthKey(sampleValue.gb) - centerKey);
  return sampleValue.a * clamp(1.0 - delta * 850.0, 0.0, 1.0);
}
`;

// McGuire, Mara and Luebke, Scalable Ambient Obscurance (HPG 2012).
const estimate = `
uniform highp sampler2D sceneDepth;
uniform vec2 depthProjection;
uniform vec4 viewRay;
uniform vec2 halfSize;
out vec4 result;
${depthFunctions}
const vec2 spiral[${sampleCount}] = vec2[](${spiral});

float fetchDepth(ivec2 pixel, ivec2 size) {
  return texelFetch(sceneDepth, clamp(pixel, ivec2(0), size - 1), 0).r;
}
vec3 positionAt(vec2 pixel, float z, vec2 size) {
  vec2 ray = (pixel / size * 2.0 - 1.0) * viewRay.xy + viewRay.zw;
  return vec3(ray, -1.0) * z;
}
vec3 adjacent(ivec2 pixel, ivec2 offset, ivec2 size) {
  ivec2 neighbor = clamp(pixel + offset, ivec2(0), size - 1);
  return positionAt(vec2(neighbor) + 0.5, viewDepth(fetchDepth(neighbor, size), depthProjection), vec2(size));
}
vec4 packVisibility(float visibility, float z, float valid) {
  float key = depthKey(z) * 255.0;
  return vec4(visibility, floor(key) / 255.0, fract(key), valid);
}
void main() {
  ivec2 size = textureSize(sceneDepth, 0);
  vec2 stride = vec2(size) / halfSize;
  ivec2 pixel = ivec2(gl_FragCoord.xy * stride);
  float raw = fetchDepth(pixel, size);
  float z = viewDepth(raw, depthProjection);
  vec3 center = positionAt(vec2(pixel) + 0.5, z, vec2(size));
  vec3 dx = dFdx(center);
  vec3 dy = dFdy(center);
  float pixelRadius = min(28.0, ${radius}.0 * (0.5 * halfSize.y / viewRay.y) / z);
  if (raw >= ${skyDepth} || pixelRadius < 1.25) {
    result = packVisibility(1.0, z, float(raw < ${skyDepth}));
    return;
  }

  // A quad derivative crossing a silhouette borrows the inward neighbor instead.
  float edge = max(2.0, z * 0.07);
  if (abs(dx.z) > edge) {
    int side = (int(gl_FragCoord.x) & 1) * 2 - 1;
    dx = (adjacent(pixel, ivec2(side, 0), size) - center) * float(side);
    if (abs(dx.z) > edge) dx = vec3(1.0, 0.0, 0.0);
  }
  if (abs(dy.z) > edge) {
    int side = (int(gl_FragCoord.y) & 1) * 2 - 1;
    dy = (adjacent(pixel, ivec2(0, side), size) - center) * float(side);
    if (abs(dy.z) > edge) dy = vec3(0.0, 1.0, 0.0);
  }
  vec3 normal = cross(dx, dy);
  normal *= inversesqrt(max(dot(normal, normal), 1e-12));
  ivec2 cell = ivec2(gl_FragCoord.xy);
  int hash = (3 * cell.x ^ (cell.y + cell.x * cell.y)) & 15;
  float angle = float(hash) * (6.28318531 / 16.0);
  float c = cos(angle);
  float s = sin(angle);
  mat2 rotation = mat2(c, s, -s, c);
  float sum = 0.0;
  for (int i = 0; i < ${sampleCount}; ++i) {
    ivec2 tap = clamp(ivec2(vec2(pixel) + 0.5 + rotation * spiral[i] * pixelRadius * stride),
      ivec2(0), size - 1);
    float tapDepth = texelFetch(sceneDepth, tap, 0).r;
    vec3 v = positionAt(vec2(tap) + 0.5, viewDepth(tapDepth, depthProjection), vec2(size)) - center;
    float distance2 = dot(v, v);
    float falloff = max(0.0, 1.0 - distance2 / ${radius * radius}.0);
    sum += float(tapDepth < ${skyDepth}) * falloff * falloff * max(0.0, (dot(v, normal) - 0.55) / (distance2 + 4.0));
  }
  float ao = min(sum * (${radius}.0 * 2.4 / ${sampleCount}.0), 0.65) * smoothstep(1.25, 3.0, pixelRadius);
  result = packVisibility(1.0 - ao, z, 1.0);
}
`;

const blur = `
uniform highp sampler2D inputTexture;
uniform ivec2 axis;
out vec4 result;
${depthFunctions}
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  ivec2 limit = textureSize(inputTexture, 0) - 1;
  vec4 center = texelFetch(inputTexture, pixel, 0);
  result = center;
  if (center.a == 0.0) return;
  float centerKey = unpackDepthKey(center.gb);
  float total = 6.0;
  float sum = 6.0 * center.r;
  for (int i = 1; i <= 2; ++i) {
    ivec2 offset = i * axis;
    vec4 a = texelFetch(inputTexture, max(pixel - offset, ivec2(0)), 0);
    vec4 b = texelFetch(inputTexture, min(pixel + offset, limit), 0);
    float spatial = i == 1 ? 4.0 : 1.0;
    vec2 weights = spatial * vec2(depthWeight(a, centerKey), depthWeight(b, centerKey));
    sum += dot(weights, vec2(a.r, b.r));
    total += weights.x + weights.y;
  }
  result.r = sum / total;
}
`;

// Used by the existing full-resolution composite, so there is no extra HDR copy.
export const sourceAmbientOcclusionComposite = `
uniform highp sampler2D aoDepth;
uniform highp sampler2D aoVisibility;
uniform vec2 aoProjection;
uniform float aoStrength;
${depthFunctions}
float ambientVisibility(vec2 uv, vec3 hdr) {
  float peak = max(max(hdr.r, hdr.g), hdr.b);
  if (peak >= 2.0) return 1.0;
  float raw = texture(aoDepth, uv).r;
  if (raw >= ${skyDepth}) return 1.0;
  float centerKey = depthKey(viewDepth(raw, aoProjection));
  ivec2 size = textureSize(aoVisibility, 0);
  vec2 coord = uv * vec2(size) - 0.5;
  ivec2 base = ivec2(floor(coord));
  vec2 f = fract(coord);
  vec4 a = texelFetch(aoVisibility, clamp(base, ivec2(0), size - 1), 0);
  vec4 b = texelFetch(aoVisibility, clamp(base + ivec2(1, 0), ivec2(0), size - 1), 0);
  vec4 c = texelFetch(aoVisibility, clamp(base + ivec2(0, 1), ivec2(0), size - 1), 0);
  vec4 d = texelFetch(aoVisibility, clamp(base + ivec2(1), ivec2(0), size - 1), 0);
  vec4 weights = vec4((1.0-f.x)*(1.0-f.y), f.x*(1.0-f.y), (1.0-f.x)*f.y, f.x*f.y)
    * vec4(depthWeight(a, centerKey), depthWeight(b, centerKey), depthWeight(c, centerKey), depthWeight(d, centerKey));
  float darkness = dot(weights, 1.0 - vec4(a.r, b.r, c.r, d.r)) / max(0.03, dot(weights, vec4(1.0)));
  return 1.0 - darkness * aoStrength * (1.0 - smoothstep(1.0, 2.0, peak));
}
`;

function target(): WebGLRenderTarget {
  return new WebGLRenderTarget(1, 1, {
    minFilter: NearestFilter, magFilter: NearestFilter, depthBuffer: false, generateMipmaps: false,
  });
}

function material<U extends Record<string, { value: unknown }>>(fragment: string, uniforms: U) {
  return Object.assign(new RawShaderMaterial({
    glslVersion: GLSL3, uniforms, blending: NoBlending, depthTest: false, depthWrite: false,
    vertexShader: 'precision highp float; in vec3 position; void main() { gl_Position = vec4(position, 1.0); }',
    fragmentShader: 'precision highp float;\nprecision highp int;\n' + fragment,
  }), { uniforms });
}

export class SourceAmbientOcclusionPass {
  readonly depthProjection = new Vector2();
  private readonly visibility = target();
  private readonly scratch = target();
  private readonly estimate = material(estimate, {
    sceneDepth: { value: null as DepthTexture | null }, depthProjection: { value: this.depthProjection },
    viewRay: { value: new Vector4() }, halfSize: { value: new Vector2() },
  });
  private readonly blur = material(blur, {
    inputTexture: { value: this.visibility.texture }, axis: { value: new Vector2(1, 0) },
  });
  private readonly geometry = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
  private readonly triangle = new Mesh<BufferGeometry, RawShaderMaterial>(this.geometry, this.estimate);
  private readonly scene = new Scene();
  private readonly camera = new OrthographicCamera();

  constructor() {
    this.triangle.frustumCulled = false;
    this.scene.add(this.triangle);
  }

  /** The input is a resolved, standard WebGL depth attachment from the scene camera. */
  render(renderer: WebGLRenderer, depthTexture: DepthTexture, camera: PerspectiveCamera): Texture {
    const { width, height } = depthTexture.image;
    if (!width || !height) throw new RangeError('Ambient occlusion requires a sized depth texture');
    const w = Math.max(1, Math.ceil(width / 2));
    const h = Math.max(1, Math.ceil(height / 2));
    this.visibility.setSize(w, h);
    this.scratch.setSize(w, h);
    const estimate = this.estimate.uniforms;
    estimate.sceneDepth.value = depthTexture;
    estimate.halfSize.value.set(w, h);
    const p = camera.projectionMatrix.elements;
    estimate.viewRay.value.set(1 / p[0], 1 / p[5], p[8] / p[0], p[9] / p[5]);
    this.depthProjection.set(camera.near, 1 - camera.near / camera.far);

    const previous = renderer.getRenderTarget();
    const face = renderer.getActiveCubeFace();
    const mip = renderer.getActiveMipmapLevel();
    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      this.draw(renderer, this.estimate, this.visibility);
      const blur = this.blur.uniforms;
      blur.inputTexture.value = this.visibility.texture;
      blur.axis.value.set(1, 0);
      this.draw(renderer, this.blur, this.scratch);
      blur.inputTexture.value = this.scratch.texture;
      blur.axis.value.set(0, 1);
      this.draw(renderer, this.blur, this.visibility);
    } finally {
      estimate.sceneDepth.value = null;
      renderer.setRenderTarget(previous, face, mip);
      renderer.autoClear = autoClear;
    }
    return this.visibility.texture;
  }

  private draw(renderer: WebGLRenderer, material: RawShaderMaterial, destination: WebGLRenderTarget): void {
    this.triangle.material = material;
    renderer.setRenderTarget(destination);
    renderer.render(this.scene, this.camera);
  }

  dispose(): void {
    this.visibility.dispose();
    this.scratch.dispose();
    this.estimate.dispose();
    this.blur.dispose();
    this.geometry.dispose();
  }
}
