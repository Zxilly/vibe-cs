import {
  BufferGeometry, Float32BufferAttribute, FloatType, GLSL3, Mesh, NearestFilter, NoBlending,
  OrthographicCamera, RawShaderMaterial, RedFormat, RGBAIntegerFormat, Scene, UnsignedIntType, Vector2, Vector4,
  WebGLRenderTarget, type Texture, type WebGLRenderer,
} from 'three';

import type { MapExposure } from '../../data/mapSceneBinary';

const tileSize = 16;
const logMin = -8;
const logRange = 13;

// histogram_cs_pc_50_cs 0-0 and 0-2. Summing each pixel's truncated bin
// yields the same first moment as summing 256 bin counts multiplied by their
// indices. WebGL2 reduces tile sums because it has no compute atomics.
const meter = `
uniform highp sampler2D sceneColor;
uniform vec4 meteringBounds;
uniform vec2 meteringBias;
uniform bool boundedMetering;
out uvec4 tile;
void main() {
  ivec2 base = ivec2(gl_FragCoord.xy) * ${tileSize};
  ivec2 remaining = min(textureSize(sceneColor, 0) - base, ivec2(${tileSize}));
  uint sum = 0u;
  vec2 metered = vec2(0.0);
  for (int y = 0; y < remaining.y; ++y) {
    for (int x = 0; x < remaining.x; ++x) {
      vec3 rgb = texelFetch(sceneColor, base + ivec2(x, y), 0).rgb;
      float luminance = dot(rgb, vec3(0.2125, 0.7154, 0.0721));
      uint bin = uint(clamp((log2(max(luminance, 0.005)) - float(${logMin})) / ${logRange}.0, 0.0, 1.0) * 255.0);
      sum += bin;
      if (boundedMetering) {
        // The VPOST exposure consumer supplies its authored tail weights and bias.
        // These statistics leave the integer histogram moment intact.
        vec2 tail = clamp(vec2(meteringBounds.x - luminance, luminance - meteringBounds.z)
          * meteringBounds.yw, 0.0, 1.0);
        tail = tail * tail * (3.0 - 2.0 * tail);
        float weight = (1.0 - tail.x) * (1.0 - tail.y);
        metered += vec2((float(bin) - dot(tail, meteringBias) * (255.0 / ${logRange}.0)) * weight, weight);
      }
    }
  }
  // RGBA32UI keeps the bin sum exact and carries both float statistics losslessly.
  tile = uvec4(sum, floatBitsToUint(metered), 1u);
}
`;

const reduce = `
uniform highp usampler2D tiles;
uvec3 sumTiles(ivec2 base, ivec2 count) {
  uint sum = 0u;
  vec2 metered = vec2(0.0);
  for (int y = 0; y < count.y; ++y) {
    for (int x = 0; x < count.x; ++x) {
      uvec3 tile = texelFetch(tiles, base + ivec2(x, y), 0).rgb;
      sum += tile.r;
      metered += uintBitsToFloat(tile.gb);
    }
  }
  return uvec3(sum, floatBitsToUint(metered));
}
`;

const groupTotals = `
${reduce}
out uvec4 outputSum;
void main() {
  ivec2 base = ivec2(gl_FragCoord.xy) * ${tileSize};
  outputSum = uvec4(sumTiles(base, min(textureSize(tiles, 0) - base, ivec2(${tileSize}))), 1u);
}
`;

const adapt = `
${reduce}
uniform highp sampler2D previous;
uniform uint pixelCount;
uniform vec2 bounds;
uniform vec2 rates;
// Applied after the clamp, as VRF's PostProcessRenderer applies the volume's compensation.
uniform float compensation;
uniform float seconds;
uniform bool reset;
uniform bool boundedMetering;
out vec4 outputSum;
void main() {
  uvec3 sum = sumTiles(ivec2(0), textureSize(tiles, 0));
  float meanBin = float(sum.r) / max(1.0, float(pixelCount));
  float luminance = exp2(meanBin * ${logRange}.0 / 255.0 + float(${logMin}));
  if (boundedMetering) {
    vec2 metered = uintBitsToFloat(sum.gb);
    if (metered.y < 1e-4) {
      float held = reset ? clamp(1.0, bounds.x, bounds.y) * compensation : texelFetch(previous, ivec2(0), 0).r;
      outputSum = vec4(held, 0.0, 0.0, 1.0);
      return;
    }
    luminance *= exp2((metered.x / metered.y - meanBin) * (${logRange}.0 / 255.0));
  }
  float target = clamp(0.18 / luminance, bounds.x, bounds.y) * compensation;
  if (!reset && rates.x > 0.0) {
    float current = texelFetch(previous, ivec2(0), 0).r;
    float currentEv = log2(current);
    float delta = log2(target) - currentEv;
    float stepSize = (delta > 0.0 ? rates.x : rates.y) * seconds;
    if (abs(delta) > stepSize) target = exp2(currentEv + sign(delta) * stepSize);
  }
  outputSum = vec4(target, 0.0, 0.0, 1.0);
}
`;

// Sample the shared exposure once per triangle vertex. It is constant over
// the viewport, including the highest-resolution composite pass.
export const exposureVertex = `
uniform highp sampler2D exposureTexture;
uniform bool hasAutoExposure;
uniform float fixedExposure;
float sceneExposure() {
  return hasAutoExposure ? texelFetch(exposureTexture, ivec2(0), 0).r : fixedExposure;
}
`;

function target(format: typeof RedFormat | typeof RGBAIntegerFormat, type: typeof FloatType | typeof UnsignedIntType) {
  return new WebGLRenderTarget(1, 1, {
    format, type, minFilter: NearestFilter, magFilter: NearestFilter,
    depthBuffer: false, generateMipmaps: false,
  });
}

function material<U extends Record<string, { value: unknown }>>(fragment: string, uniforms: U) {
  return Object.assign(new RawShaderMaterial({
    glslVersion: GLSL3, uniforms, blending: NoBlending, depthTest: false, depthWrite: false,
    vertexShader: 'precision highp float; in vec3 position; void main() { gl_Position = vec4(position, 1.0); }',
    fragmentShader: 'precision highp float;\nprecision highp int;\n' + fragment,
  }), { uniforms });
}

export class SourceExposure {
  private readonly tiles = target(RGBAIntegerFormat, UnsignedIntType);
  private readonly groups = target(RGBAIntegerFormat, UnsignedIntType);
  private readonly reduce = material(groupTotals, { tiles: { value: this.tiles.texture } });
  private readonly history = [target(RedFormat, FloatType), target(RedFormat, FloatType)] as const;
  private readonly meter;
  private readonly adapt;
  private readonly geometry = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
  private readonly triangle: Mesh<BufferGeometry, RawShaderMaterial>;
  private readonly scene = new Scene();
  private readonly camera = new OrthographicCamera();
  private index: 0 | 1 = 0;
  private initialized = false;
  private materialGeneration: number | undefined;

  constructor(settings: MapExposure) {
    const metering = settings.metering;
    const shadows = metering != null && metering.minShadowLum >= 0 && metering.maxShadowLum > metering.minShadowLum;
    const highlights = metering != null && metering.minHighlightLum >= 0 && metering.maxHighlightLum > metering.minHighlightLum;
    const boundedMetering = { value: shadows || highlights };
    this.meter = material(meter, {
      sceneColor: { value: null as Texture | null }, boundedMetering,
      meteringBounds: { value: new Vector4(
        shadows ? metering.maxShadowLum : 0, shadows ? 1 / (metering.maxShadowLum - metering.minShadowLum) : 0,
        highlights ? metering.minHighlightLum : 0, highlights ? 1 / (metering.maxHighlightLum - metering.minHighlightLum) : 0) },
      meteringBias: { value: new Vector2(shadows ? metering.exposureBiasShadows : 0,
        highlights ? metering.exposureBiasHighlights : 0) },
    });
    this.adapt = material(adapt, {
      tiles: { value: this.groups.texture }, previous: { value: null as Texture | null },
      bounds: { value: new Vector2(settings.min, settings.max) },
      rates: { value: new Vector2(settings.speedUp, settings.speedDown) },
      compensation: { value: settings.compensation },
      seconds: { value: 0 }, reset: { value: true }, pixelCount: { value: 0 }, boundedMetering,
    });
    this.triangle = new Mesh(this.geometry, this.meter);
    this.triangle.frustumCulled = false;
    this.scene.add(this.triangle);
  }

  /** Invalidate history before the next draw, even if the replay tick is unchanged. */
  invalidate(): void {
    this.initialized = false;
  }

  /** Null time starts a shot. A material revision change also forces a fresh meter. */
  render(renderer: WebGLRenderer, sceneColor: Texture, seconds: number | null, materialGeneration?: number): Texture {
    const current = this.history[this.index];
    const reset = !this.initialized || seconds === null || seconds < 0 || materialGeneration !== this.materialGeneration;
    if (!reset && seconds === 0) return current.texture;
    const destination = this.history[this.index === 0 ? 1 : 0];
    const previousTarget = renderer.getRenderTarget();
    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      const { width, height } = sceneColor;
      this.tiles.setSize(Math.ceil(width / tileSize), Math.ceil(height / tileSize));
      this.groups.setSize(Math.ceil(this.tiles.width / tileSize), Math.ceil(this.tiles.height / tileSize));
      this.meter.uniforms.sceneColor.value = sceneColor;
      this.triangle.material = this.meter;
      renderer.setRenderTarget(this.tiles);
      renderer.render(this.scene, this.camera);

      this.triangle.material = this.reduce;
      renderer.setRenderTarget(this.groups);
      renderer.render(this.scene, this.camera);

      const uniforms = this.adapt.uniforms;
      uniforms.pixelCount.value = width * height;
      uniforms.previous.value = reset ? null : current.texture;
      uniforms.reset.value = reset;
      uniforms.seconds.value = reset ? 0 : seconds ?? 0;
      this.triangle.material = this.adapt;
      renderer.setRenderTarget(destination);
      renderer.render(this.scene, this.camera);
    } finally {
      renderer.setRenderTarget(previousTarget);
      renderer.autoClear = autoClear;
    }
    this.index = this.index === 0 ? 1 : 0;
    this.initialized = true;
    this.materialGeneration = materialGeneration;
    return destination.texture;
  }

  dispose(): void {
    this.tiles.dispose();
    this.groups.dispose();
    this.reduce.dispose();
    for (const target of this.history) target.dispose();
    this.geometry.dispose();
    this.meter.dispose();
    this.adapt.dispose();
  }
}
