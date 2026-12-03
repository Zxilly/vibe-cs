import {
  BufferGeometry, Float32BufferAttribute, FloatType, GLSL3, Mesh, NearestFilter, NoBlending,
  OrthographicCamera, RawShaderMaterial, RGFormat, Scene, Vector2, Vector4, WebGLRenderTarget,
  type DepthTexture, type PerspectiveCamera, type Texture, type WebGLRenderer,
} from 'three';

const skyDepth = 0.9999;
const radius = 24; // Source units
const bias = 0.55;
const strength = 1;

const depthFunctions = `
float viewDepth(float depth, vec2 projection) {
  return projection.x / (1.0 - projection.y * depth);
}
float depthKey(float z) {
  return clamp(0.0002 * abs(z), 0.0, 1.0);
}
float depthWeight(float tapKey, float centerKey) {
  return max(0.0, 1.0 - 2000.0 * abs(tapKey - centerKey));
}
`;

// CS2 1.42.0.1 ssao_scalable_ambient_obscurance_vulkan_50_ps 0-0.
const estimate = `
uniform highp sampler2D sceneDepth;
uniform vec2 depthProjection;
uniform vec4 viewRay;
uniform vec2 halfSize;
out vec4 result;
${depthFunctions}

vec3 positionAt(vec2 pixel, float z) {
  vec2 ray = (pixel / halfSize * 2.0 - 1.0) * viewRay.xy + viewRay.zw;
  return vec3(ray, -1.0) * z;
}
float fetchDepth(ivec2 pixel, vec2 stride) {
  return texelFetch(sceneDepth, ivec2((vec2(pixel) + 0.5) * stride), 0).r;
}

// ssao_downsample_depth_pc_50_ps 0-0 selects one texel in each quad.
// Its checkerboard offset alternates every mip, so a single base-depth
// lookup yields the same sample without allocating and drawing the pyramid.
ivec2 depthMipTexel(ivec2 tap, int level) {
  ivec2 pixel = clamp(tap >> level, ivec2(0), max(ivec2(halfSize) >> level, ivec2(1)) - 1);
  ivec2 parity = pixel & 1;
  ivec2 inverted = 1 - parity.yx;
  ivec2 lowBits = (level & 1) == 0
    ? parity * 21 + inverted * 10 : inverted * 21 + parity * 10;
  return min((pixel << level) | (lowBits & ((1 << level) - 1)), ivec2(halfSize) - 1);
}

void main() {
  ivec2 size = textureSize(sceneDepth, 0);
  vec2 stride = vec2(size) / halfSize;
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  float raw = fetchDepth(pixel, stride);
  float z = viewDepth(raw, depthProjection);
  vec3 center = positionAt(gl_FragCoord.xy, z);
  vec3 normalVector = cross(dFdx(center), dFdy(center));
  float normalLength2 = dot(normalVector, normalVector);
  float pixelRadius = abs(${radius}.0 * (0.5 * halfSize.y / viewRay.y) / z);
  if (raw >= ${skyDepth} || pixelRadius <= 1.0 || normalLength2 == 0.0) {
    result = vec4(1.0, depthKey(z), 0.0, 1.0);
    return;
  }
  vec3 normal = normalVector * inversesqrt(normalLength2);
  // Source uses top-left pixel coordinates. Reflect the tap's Y into WebGL.
  int y = int(halfSize.y) - 1 - pixel.y;
  float pixelHash = 8.0 * float((3 * pixel.x) ^ (y + pixel.x * y));
  float sum = 0.0;
  for (int i = 0; i < 11; ++i) {
    float sampleIndex = float(i) + 0.5;
    float angle = sampleIndex * 3.996364116668701 + pixelHash;
    angle -= 6.2831854820251465 * trunc(angle / 6.2831854820251465);
    float sampleRadius = sampleIndex * 0.09090909361839294 * pixelRadius;
    ivec2 tap = pixel + ivec2(vec2(cos(angle), -sin(angle)) * sampleRadius);
    int level = clamp(int(floor(log2(sampleRadius))) - 3, 0, 5);
    ivec2 sourceTap = ivec2(tap.x, int(halfSize.y) - 1 - tap.y);
    ivec2 mipTap = depthMipTexel(sourceTap, level);
    mipTap.y = int(halfSize.y) - 1 - mipTap.y;
    float tapZ = viewDepth(fetchDepth(mipTap, stride), depthProjection);
    vec3 v = positionAt(vec2(tap) + 0.5, tapZ) - center;
    sum += 4.0 * max(1.0 - dot(v, v) * (1.0 / ${radius * radius}.0), 0.0)
      * max(dot(v, normal) - ${bias}, 0.0);
  }
  float visibility = pow(clamp(1.0 - (${strength}.0 * sum) / (11.0 * ${radius}.0), 0.0, 1.0), 1.4);
  result = vec4(visibility, depthKey(z), 0.0, 1.0);
}
`;

// CS2 1.42.0.1 ssao_bilateral_blur_pc_50_ps 0-0, instructions 0–85.
const blur = `
uniform highp sampler2D inputTexture;
uniform ivec2 axis;
out vec4 result;
${depthFunctions}
const float weights[4] = float[4](0.444893, 0.422649, 0.392902, 0.362970);
vec2 loadTap(ivec2 pixel, ivec2 size) {
  return any(lessThan(pixel, ivec2(0))) || any(greaterThanEqual(pixel, size))
    ? vec2(0.0) : texelFetch(inputTexture, pixel, 0).rg;
}
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  ivec2 size = textureSize(inputTexture, 0);
  vec2 center = texelFetch(inputTexture, pixel, 0).rg;
  float total = 0.153170;
  float sum = 0.153170 * center.r;
  for (int i = -4; i <= 4; ++i) {
    if (i == 0) continue;
    vec2 tap = loadTap(pixel + (2 * i) * axis, size);
    float weight = weights[abs(i) - 1] * depthWeight(tap.g, center.g);
    sum += weight * tap.r;
    total += weight;
  }
  result = vec4(sum / (total + 0.0001), center.g, 0.0, 1.0);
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
    * vec4(depthWeight(a.g, centerKey), depthWeight(b.g, centerKey), depthWeight(c.g, centerKey), depthWeight(d.g, centerKey));
  float darkness = dot(weights, 1.0 - vec4(a.r, b.r, c.r, d.r)) / max(0.03, dot(weights, vec4(1.0)));
  return 1.0 - darkness * aoStrength * (1.0 - smoothstep(1.0, 2.0, peak));
}
`;

function target(): WebGLRenderTarget {
  return new WebGLRenderTarget(1, 1, {
    format: RGFormat, type: FloatType, minFilter: NearestFilter, magFilter: NearestFilter, depthBuffer: false, generateMipmaps: false,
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
