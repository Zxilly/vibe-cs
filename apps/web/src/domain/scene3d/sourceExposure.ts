import {
  BufferGeometry, Float32BufferAttribute, FloatType, GLSL3, Mesh, NearestFilter, NoBlending,
  OrthographicCamera, RawShaderMaterial, RedFormat, RGFormat, Scene, Vector2, Vector4,
  WebGLRenderTarget, type Texture, type WebGLRenderer,
} from 'three';

import type { MapExposure } from '../../data/mapSceneBinary';

const tilesX = 16;
const tilesY = 9;
const tileSize = 8;

/** VPOST luminance transition bounds in linear scene units, with bias in EV. */
export interface SourceExposureMetering {
  readonly minShadowLum: number;
  readonly maxShadowLum: number;
  readonly minHighlightLum: number;
  readonly maxHighlightLum: number;
  readonly exposureBiasShadows: number;
  readonly exposureBiasHighlights: number;
}

// VRF luminance_histogram.slang (MIT, see public/licenses). The histogram's
// weighted sum is equivalent to averaging the quantized bin of each sample.
const meter = `
uniform highp sampler2D sceneColor;
uniform vec4 meteringBounds;
uniform vec2 meteringBias;
uniform bool boundedMetering;
out vec2 tile;
void main() {
  ivec2 base = ivec2(gl_FragCoord.xy) * ${tileSize};
  vec2 stepSize = vec2(textureSize(sceneColor, 0)) / vec2(${tilesX * tileSize}, ${tilesY * tileSize});
  float sum = 0.0;
  float count = 0.0;
  for (int y = 0; y < ${tileSize}; ++y) {
    for (int x = 0; x < ${tileSize}; ++x) {
      ivec2 pixel = ivec2((vec2(base + ivec2(x, y)) + 0.5) * stepSize);
      vec3 rgb = texelFetch(sceneColor, pixel, 0).rgb;
      float luminance = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
      float bin = floor(255.0 * clamp((log2(max(luminance, 0.005)) + 8.0) / 13.0, 0.0, 1.0));
      if (boundedMetering) {
        // Trim the tails with VPOST luminance ramps instead of sorting all bins.
        vec2 tail = clamp(vec2(meteringBounds.x - luminance, luminance - meteringBounds.z)
          * meteringBounds.yw, 0.0, 1.0);
        tail = tail * tail * (3.0 - 2.0 * tail);
        float weight = (1.0 - tail.x) * (1.0 - tail.y);
        bin -= dot(tail, meteringBias) * (255.0 / 13.0);
        sum += bin * weight;
        count += weight;
      } else {
        sum += bin;
      }
    }
  }
  tile = vec2(sum, boundedMetering ? count : ${tileSize ** 2}.0) / ${tileSize ** 2}.0;
}
`;

const adapt = `
uniform highp sampler2D tiles;
uniform highp sampler2D previous;
uniform vec2 bounds;
uniform vec2 rates;
uniform float seconds;
uniform bool reset;
uniform bool boundedMetering;
out float exposure;
void main() {
  vec2 sum = vec2(0.0);
  for (int y = 0; y < ${tilesY}; ++y) {
    for (int x = 0; x < ${tilesX}; ++x) {
      sum += texelFetch(tiles, ivec2(x, y), 0).rg;
    }
  }
  if (boundedMetering && sum.y < 1e-4) {
    // A fully rejected frame cannot change exposure. Cuts start from neutral EV.
    exposure = reset ? clamp(1.0, bounds.x, bounds.y) : texelFetch(previous, ivec2(0), 0).r;
    return;
  }
  float logLum = boundedMetering
    ? (sum.x / sum.y) * (13.0 / 255.0)
    : sum.x * (13.0 / ${tilesX * tilesY * 255}.0);
  float luminance = exp2(logLum - 8.0);
  float target = clamp(0.18 / luminance, bounds.x, bounds.y);
  exposure = target;
  if (!reset && rates.x > 0.0) {
    float current = texelFetch(previous, ivec2(0), 0).r;
    float currentEv = log2(current);
    float delta = log2(target) - currentEv;
    float stepSize = (delta > 0.0 ? rates.x : rates.y) * seconds;
    if (abs(delta) > stepSize) exposure = exp2(currentEv + sign(delta) * stepSize);
  }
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

function target(width: number, height: number, format: typeof RedFormat | typeof RGFormat = RedFormat) {
  // Float32 preserves small EV steps even at high frame rates.
  return new WebGLRenderTarget(width, height, {
    format, type: FloatType, minFilter: NearestFilter, magFilter: NearestFilter,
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
  private readonly tiles = target(tilesX, tilesY, RGFormat);
  private readonly history = [target(1, 1), target(1, 1)] as const;
  private readonly boundedMetering = { value: false };
  private readonly meter = material(meter, {
    sceneColor: { value: null as Texture | null }, boundedMetering: this.boundedMetering,
    meteringBounds: { value: new Vector4() }, meteringBias: { value: new Vector2() },
  });
  private readonly adapt;
  private readonly geometry = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
  private readonly triangle = new Mesh<BufferGeometry, RawShaderMaterial>(this.geometry, this.meter);
  private readonly scene = new Scene();
  private readonly camera = new OrthographicCamera();
  private index: 0 | 1 = 0;
  private initialized = false;
  private materialGeneration: number | undefined;

  constructor(settings: MapExposure & Partial<SourceExposureMetering>) {
    this.adapt = material(adapt, {
      tiles: { value: this.tiles.texture }, previous: { value: null as Texture | null },
      bounds: { value: new Vector2(settings.min, settings.max) },
      rates: { value: new Vector2(settings.speedUp, settings.speedDown) },
      seconds: { value: 0 }, reset: { value: true }, boundedMetering: this.boundedMetering,
    });
    this.setMetering(settings);
    this.triangle.frustumCulled = false;
    this.scene.add(this.triangle);
  }

  setMetering(settings: Partial<SourceExposureMetering> | null): void {
    const minShadow = settings?.minShadowLum ?? 0;
    const maxShadow = settings?.maxShadowLum ?? 0;
    const minHighlight = settings?.minHighlightLum ?? 0;
    const maxHighlight = settings?.maxHighlightLum ?? 0;
    const shadow = Number.isFinite(maxShadow) && minShadow >= 0 && maxShadow > minShadow;
    const highlight = Number.isFinite(maxHighlight) && minHighlight >= 0 && maxHighlight > minHighlight;
    const shadowScale = shadow ? 1 / Math.max(1e-6, maxShadow - minShadow) : 0;
    const highlightScale = highlight ? 1 / Math.max(1e-6, maxHighlight - minHighlight) : 0;
    const shadowEnd = shadow ? maxShadow : 0;
    const highlightStart = highlight ? minHighlight : 0;
    const shadowBias = settings?.exposureBiasShadows ?? 0;
    const highlightBias = settings?.exposureBiasHighlights ?? 0;
    const shadowEv = shadow && Number.isFinite(shadowBias) ? shadowBias : 0;
    const highlightEv = highlight && Number.isFinite(highlightBias) ? highlightBias : 0;
    const bounds = this.meter.uniforms.meteringBounds.value;
    const bias = this.meter.uniforms.meteringBias.value;
    if (bounds.x === shadowEnd && bounds.y === shadowScale && bounds.z === highlightStart
      && bounds.w === highlightScale && bias.x === shadowEv && bias.y === highlightEv) return;
    bounds.set(shadowEnd, shadowScale, highlightStart, highlightScale);
    bias.set(shadowEv, highlightEv);
    this.boundedMetering.value = shadow || highlight;
    this.invalidate();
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
      this.meter.uniforms.sceneColor.value = sceneColor;
      this.triangle.material = this.meter;
      renderer.setRenderTarget(this.tiles);
      renderer.render(this.scene, this.camera);

      const uniforms = this.adapt.uniforms;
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
    for (const target of this.history) target.dispose();
    this.geometry.dispose();
    this.meter.dispose();
    this.adapt.dispose();
  }
}
