/**
 * The map's light in a multisampled half-float target, and the one pass that
 * tonemaps it onto the canvas with the eye adaptation, bloom, vignette and
 * colour correction of the map's post processing volume. The overlays are drawn
 * after it, over its depth.
 */
import {
  AlwaysDepth, BufferAttribute, BufferGeometry, ClampToEdgeWrapping, Data3DTexture, DepthTexture, HalfFloatType, LinearFilter,
  Mesh, NearestFilter, NearestMipmapNearestFilter, OrthographicCamera, RedFormat, Scene, ShaderMaterial, UnsignedIntType, Vector2,
  Vector3, Vector4, WebGLRenderTarget,
  type Camera, type IUniform, type Object3D, type Texture, type WebGLRenderer,
} from 'three';

import type { MapBloom, MapPost } from '../../data/vmsc/post';
import { tonemapCurve } from './mapSceneMath';

/**
 * Samples of the map's light. Cutouts turn their sharpened edge into coverage of
 * these; two leave foliage visibly stippled, for a few percent less frame time.
 */
const MAP_SAMPLES = 4;
/** Rendering into a half-float target. */
const HDR_EXTENSIONS = ['EXT_color_buffer_half_float', 'EXT_color_buffer_float'];
/** The factor the game applies to the exposed scene before the curve (source-assets `Tonemap::PRE_SCALE`). */
const PRE_SCALE = 2.8;
/** Levels of the bloom chain, from a quarter of the map's size down (VRF's BloomRenderer). */
const BLOOM_LEVELS = 4;
/** No bloom where a quarter of the map is narrower than this (VRF's BloomRenderer). */
const MIN_BLOOM_SIZE = 16;
/** Texels a side of the luminance meter, a power of two so that its last level is the mean of all. */
const METER_SIZE = 64;
const METER_LEVEL = Math.log2(METER_SIZE);

/** One triangle over the viewport. */
const POST_VERTEX = `
void main() {
  gl_Position = vec4(position.xy, 0.0, 1.0);
}
`;

/**
 * The scene's mean luminance as CS2's auto exposure measures it (VRF msaa_resolve.comp.slang and
 * luminance_histogram.slang): each pixel's luminance in one of 255 steps of log2 luminance from -8 to 5, the steps
 * averaged. Each meter texel averages a 4x4 grid of its share of the aperture; the mean of the texels is the
 * target's last level.
 */
const METER_FRAGMENT = `
uniform sampler2D sceneColor;
uniform vec4 aperture;  // the map's pixels in the scene target: origin and size
const vec3 LUMA = vec3(0.2125, 0.7154, 0.0721);

void main() {
  vec2 cell = aperture.zw / float(METER_SIZE);
  vec2 corner = aperture.xy + floor(gl_FragCoord.xy) * cell;
  float steps = 0.0;
  for (int y = 0; y < 4; y++) {
    for (int x = 0; x < 4; x++) {
      vec3 texel = texelFetch(sceneColor, ivec2(corner + (vec2(x, y) + 0.5) * 0.25 * cell), 0).rgb;
      // NaN and +Inf count as black, as in msaa_resolve: one would otherwise poison the mean and the frame's exposure.
      vec3 color = mix(vec3(0.0), clamp(texel, 0.0, 65504.0), lessThanEqual(texel, vec3(65504.0)));
      float logLuminance = log2(max(dot(color, LUMA), 0.005));
      steps += floor(clamp((logLuminance + 8.0) / 13.0, 0.0, 1.0) * 255.0);
    }
  }
  gl_FragColor = vec4(steps / (16.0 * 255.0), 0.0, 0.0, 1.0);
}
`;

/**
 * CS2's eye adaptation as it converges on a still view (VRF PostProcessRenderer.AutoAdjustExposure): middle grey,
 * 0.18, over the metered mean luminance; below the range's minimum the minimum, else at most its maximum, which
 * also decides an inverted range; times the compensation. One without eye adaptation.
 */
const EXPOSURE = `
uniform sampler2D meter;
uniform vec4 exposureRange;  // minimum, maximum, compensation, whether the scene is metered

float mapExposure() {
  if (exposureRange.w == 0.0) return 1.0;
  float luminance = exp2(texelFetch(meter, ivec2(0), METER_LEVEL).r * 13.0 - 8.0);
  float target = 0.18 / luminance;
  return (target < exposureRange.x ? exposureRange.x : min(exposureRange.y, target)) * exposureRange.z;
}
`;

/**
 * The map's light after every blend, to the canvas, in the order of VRF's
 * post_processing.frag.slang: exposure, blur and added bloom, the vignette, the
 * filmic curve, the sRGB encode, screened bloom, the colour correction table,
 * the dither. Its depth goes along, so that what is drawn later hides behind the
 * map. The target has the canvas's size, so a pixel reads its own texel.
 */
const POST_FRAGMENT = `${EXPOSURE}
uniform sampler2D sceneColor;
uniform sampler2D sceneDepth;
uniform vec4 aperture;    // the map's pixels on the canvas: origin and size
uniform vec4 toneCurve;
uniform vec4 toneRange;   // toe term, exposure bias times the curve's factor, white point, 1 / curve(white point)
uniform bool bloomOn;
uniform sampler2D bloomColor;
uniform vec4 bloomPlace;  // a pixel's uv in the bloom: gl_FragCoord.xy * xy + zw
uniform vec2 bloomClamp;  // the last texel centre of the bloom, in uv
uniform vec4 bloomMix;    // share of the exposed light kept, bloom added before the curve, exposure bias, screened share
uniform vec4 vignetteShape;  // centre, radius (0 without a vignette), radius plus feather
uniform vec4 vignetteTint;   // tint, the exponent of the norm
uniform float vignetteScale; // what remains of the light where the darkening is complete
uniform sampler3D grade;
uniform vec3 gradeRange;  // the table's texel centres as scale and offset, and its weight

vec3 toneCurveOf(vec3 exposed) {
  vec3 x = min(exposed, vec3(toneRange.z));
  vec3 value = x * (toneCurve.x * x + toneCurve.y) / max(x * (toneCurve.z * x + toneCurve.w) + toneRange.x, vec3(1e-6));
  return max(value * toneRange.w, vec3(0.0));
}

/*
 * VRF's ApplyVignette: each edge is the radius over the distance from the centre in the superellipse norm, so the
 * darkening runs from the radius to the radius plus the feather.
 */
vec3 vignette(vec3 c) {
  vec2 uv = (gl_FragCoord.xy - aperture.xy) / aperture.zw;
  vec2 distance = max(abs(uv * 2.0 - 1.0 - vignetteShape.xy), vec2(1e-6));
  float exponent = vignetteTint.w;
  vec2 inner = pow(vec2(vignetteShape.z) * distance, vec2(exponent));
  vec2 outer = pow(vec2(vignetteShape.w) * distance, vec2(exponent));
  float innerEdge = vignetteShape.z * vignetteShape.z * pow(inner.x + inner.y, -1.0 / exponent);
  float outerEdge = vignetteShape.w * vignetteShape.w * pow(outer.x + outer.y, -1.0 / exponent);
  float clear = 1.0 - smoothstep(innerEdge, outerEdge, 1.0);
  return mix(vignetteTint.rgb * c, c, clear) * mix(vignetteScale, 1.0, clear);
}

/* Up to one 255th either way (VRF's PostProcessRenderer: 2 / 255 peak to peak), so that the 8-bit canvas does not band. */
vec3 dither(vec3 c) {
  vec3 noise = fract(52.9829189 * fract(vec3(
    dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715)),
    dot(gl_FragCoord.xy + vec2(47.0, 17.0), vec2(0.06711056, 0.00583715)),
    dot(gl_FragCoord.xy + vec2(13.0, 61.0), vec2(0.06711056, 0.00583715)))));
  return c + (noise - 0.5) * (2.0 / 255.0);
}

void main() {
  ivec2 texel = ivec2(gl_FragCoord.xy);
  float exposure = mapExposure();
  vec3 exposed = texelFetch(sceneColor, texel, 0).rgb * exposure * toneRange.y;
  vec3 bloom = vec3(0.0);
  if (bloomOn) {
    bloom = textureLod(bloomColor, min(gl_FragCoord.xy * bloomPlace.xy + bloomPlace.zw, bloomClamp), 0.0).rgb;
    exposed = exposed * bloomMix.x + bloom * bloomMix.y;
  }
  if (vignetteShape.z > 0.0) exposed = vignette(exposed);
  gl_FragColor = vec4(toneCurveOf(exposed), 1.0);
  #include <colorspace_fragment>
  if (bloomOn) {
    // The bloom is of the exposed scene, and takes the exposure once more (VRF's screen bloom).
    vec3 screen = bloom * exposure * bloomMix.z;
    screen = clamp(screen / (screen + 0.187) * 1.035, 0.0, 1.0) * bloomMix.w;
    gl_FragColor.rgb += screen - gl_FragColor.rgb * screen;
  }
  if (gradeRange.z > 0.0) {
    vec3 graded = textureLod(grade, clamp(gl_FragColor.rgb, 0.0, 1.0) * gradeRange.x + gradeRange.y, 0.0).rgb;
    gl_FragColor.rgb = mix(gl_FragColor.rgb, graded, gradeRange.z);
  }
  gl_FragColor.rgb = dither(gl_FragColor.rgb);
  gl_FragDepth = texelFetch(sceneDepth, texel, 0).r;
}
`;

/**
 * The first bloom level, from the map's light as CS2 thresholds it (VRF's
 * downsample_bloomthreshold.frag.slang, mode 1): a 6x6 block of texels, exposed
 * and Karis encoded, averaged into 13 overlapping bilinear taps that are each
 * decoded and thresholded, then weighted together. The eye adaptation's
 * exposure enters the threshold twice, the bias once, as in the game.
 */
const THRESHOLD_FRAGMENT = `${EXPOSURE}
uniform sampler2D sceneColor;
uniform vec4 aperture;   // the map's pixels in the scene target: origin and size
uniform vec4 threshold;  // 1 / width, -threshold / width, the largest strength, exposure bias
const vec3 LUMINANCE = vec3(0.3, 0.59, 0.11);

float max3(vec3 c) {
  return max(c.r, max(c.g, c.b));
}

vec3 encoded(ivec2 at, float exposure) {
  ivec2 texel = clamp(at, ivec2(0), ivec2(aperture.zw) - 1) + ivec2(aperture.xy);
  vec3 color = clamp(texelFetch(sceneColor, texel, 0).rgb, 0.0, 65504.0) * exposure;
  return color / (1.0 + max3(color));
}

void main() {
  float exposure = mapExposure();
  ivec2 base = ivec2(gl_FragCoord.xy) * 4 - 1;
  vec3 texels[36];
  for (int y = 0; y < 6; y++) {
    for (int x = 0; x < 6; x++) texels[y * 6 + x] = encoded(base + ivec2(x, y), exposure * threshold.w);
  }
  vec3 taps[25];
  for (int y = 0; y < 5; y++) {
    for (int x = 0; x < 5; x++) {
      int at = y * 6 + x;
      vec3 average = (texels[at] + texels[at + 1] + texels[at + 6] + texels[at + 7]) * 0.25;
      vec3 light = average / (1.0 - max3(average));
      taps[y * 5 + x] = light * clamp(exposure * dot(light, LUMINANCE) * threshold.x + threshold.y, 0.0, 1.0);
    }
  }
  vec3 centre = taps[6] + taps[8] + taps[16] + taps[18];
  vec3 corners = (taps[0] + taps[2] + taps[10] + taps[12]) + (taps[2] + taps[4] + taps[12] + taps[14])
    + (taps[10] + taps[12] + taps[20] + taps[22]) + (taps[12] + taps[14] + taps[22] + taps[24]);
  gl_FragColor = vec4((centre * 0.125 + corners * 0.03125) * threshold.z, 1.0);
}
`;

/** A 2x2 box of the level above: one bilinear tap on their shared corner. */
const DOWNSAMPLE_FRAGMENT = `
uniform sampler2D source;
uniform vec2 texel;  // one over the source target's size

void main() {
  gl_FragColor = vec4(clamp(textureLod(source, gl_FragCoord.xy * 2.0 * texel, 0.0).rgb, 0.0, 65504.0), 1.0);
}
`;

/** One direction of VRF's four-tap bloom Gaussian (gaussian_bloom_blur.frag.slang), clamped to the level. */
const BLUR_FRAGMENT = `
uniform sampler2D source;
uniform vec4 texel;  // one over the target's size; the level's last texel centre, in pixels
uniform vec2 direction;
const float OFFSETS[4] = float[4](-2.196197, -0.430063, 1.0, 2.196197);
const float WEIGHTS[4] = float[4](0.121596, 0.529213, 0.227595, 0.121596);

void main() {
  vec3 sum = vec3(0.0);
  for (int i = 0; i < 4; i++) {
    sum += textureLod(source, min(gl_FragCoord.xy + direction * OFFSETS[i], texel.zw) * texel.xy, 0.0).rgb * WEIGHTS[i];
  }
  gl_FragColor = vec4(sum, 1.0);
}
`;

/**
 * The level below upsampled, a tent of nine taps (CS2's) or, for the last pass, a
 * box of four, over this level, each tinted by its blur weight. Without
 * dual-source blending the sum goes to a target of its own.
 */
const COMBINE_FRAGMENT = `
uniform sampler2D below;
uniform sampler2D level;
uniform vec4 belowPlace;  // a pixel of this level in the uv of the one below; that one's last texel centre in uv
uniform vec2 levelTexel;  // one over this level's target size
uniform vec3 belowTint;
uniform vec3 levelTint;
#ifdef TENT
const float RADIUS = 3.1;
#else
const float RADIUS = 1.0;
#endif

vec3 tap(vec2 uv) {
  return textureLod(below, uv, 0.0).rgb;
}

void main() {
  vec2 low = min((gl_FragCoord.xy - RADIUS) * belowPlace.xy, belowPlace.zw);
  vec2 high = min((gl_FragCoord.xy + RADIUS) * belowPlace.xy, belowPlace.zw);
  vec3 corners = tap(low) + tap(vec2(low.x, high.y)) + tap(high) + tap(vec2(high.x, low.y));
#ifdef TENT
  vec2 middle = min(gl_FragCoord.xy * belowPlace.xy, belowPlace.zw);
  vec3 edges = tap(vec2(middle.x, low.y)) + tap(vec2(middle.x, high.y)) + tap(vec2(low.x, middle.y)) + tap(vec2(high.x, middle.y));
  vec3 upsampled = tap(middle) * 0.25 + corners * 0.0625 + edges * 0.125;
#else
  vec3 upsampled = corners * 0.25;
#endif
  gl_FragColor = vec4(upsampled * belowTint + textureLod(level, gl_FragCoord.xy * levelTexel, 0.0).rgb * levelTint, 1.0);
}
`;

type Uniforms = Record<string, IUniform>;
/** What every pass that applies the exposure reads. */
const EXPOSURE_DEFINES = { METER_LEVEL: String(METER_LEVEL) };

const pass = (fragmentShader: string, uniforms: Uniforms, defines: Record<string, string> = {}) =>
  new ShaderMaterial({ uniforms, defines, vertexShader: POST_VERTEX, fragmentShader, depthTest: false, depthWrite: false });

const vec2 = (material: ShaderMaterial, name: string) => material.uniforms[name]!.value as Vector2;
const vec3 = (material: ShaderMaterial, name: string) => material.uniforms[name]!.value as Vector3;
const vec4 = (material: ShaderMaterial, name: string) => material.uniforms[name]!.value as Vector4;

const bloomTarget = () => new WebGLRenderTarget(1, 1, {
  type: HalfFloatType, depthBuffer: false, stencilBuffer: false, minFilter: LinearFilter, magFilter: LinearFilter,
  wrapS: ClampToEdgeWrapping, wrapT: ClampToEdgeWrapping,
});

/**
 * CS2's bloom of the map's light (VRF's BloomRenderer): a thresholded quarter of
 * it, halved three times, each level blurred, then summed upwards, each level
 * weighted by its tint. Levels are anchored at their targets' origin, sized by
 * the aperture; the targets have a quarter of the scene target's size and halve.
 */
class MapSceneBloom {
  /** A level after its blur, and the same size again for the other direction and the upward sum. */
  private readonly levels = Array.from({ length: BLOOM_LEVELS }, () => ({ blurred: bloomTarget(), summed: bloomTarget() }));
  private readonly threshold: ShaderMaterial;
  private readonly downsample = pass(DOWNSAMPLE_FRAGMENT, { source: { value: null }, texel: { value: new Vector2() } });
  private readonly blur = pass(BLUR_FRAGMENT, { source: { value: null }, texel: { value: new Vector4() }, direction: { value: new Vector2() } });
  private readonly combineUniforms = () => ({
    below: { value: null }, level: { value: null }, belowPlace: { value: new Vector4() }, levelTexel: { value: new Vector2() },
    belowTint: { value: new Vector3() }, levelTint: { value: new Vector3() },
  });
  private readonly tent = pass(COMBINE_FRAGMENT, this.combineUniforms(), { TENT: '' });
  private readonly box = pass(COMBINE_FRAGMENT, this.combineUniforms());
  private readonly materials: readonly ShaderMaterial[];
  private readonly quad: Mesh;
  private readonly scene = new Scene();
  private readonly camera = new OrthographicCamera();
  /** Tint times weight of the five blur buffers, 1/2 to 1/32 of the screen. */
  private tints: readonly Vector3[] = [];
  private readonly region = new Vector2();

  /** `exposure`: the eye adaptation's uniforms, shared with the post pass. */
  constructor(fullscreen: BufferGeometry, exposure: Uniforms) {
    this.threshold = pass(THRESHOLD_FRAGMENT, {
      ...exposure, sceneColor: { value: null }, aperture: { value: new Vector4() }, threshold: { value: new Vector4() },
    }, EXPOSURE_DEFINES);
    this.materials = [this.threshold, this.downsample, this.blur, this.tent, this.box];
    this.quad = new Mesh(fullscreen, this.threshold);
    this.quad.frustumCulled = false;
    this.scene.add(this.quad);
  }

  /** The first level's target. */
  get first(): WebGLRenderTarget {
    return this.levels[0]!.summed;
  }

  /** A quarter of the scene target's size, halved per level. */
  setSize(width: number, height: number): void {
    this.levels.forEach(({ blurred, summed }, index) => {
      const [w, h] = [Math.max(1, Math.floor(width / 4) >> index), Math.max(1, Math.floor(height / 4) >> index)];
      blurred.setSize(w, h);
      summed.setSize(w, h);
    });
  }

  /** `bias`: the curve's exposure bias, which scales the scene with the eye adaptation's exposure. */
  set(bloom: MapBloom, bias: number): void {
    const largest = Math.max(...bloom.strengths);
    vec4(this.threshold, 'threshold').set(1 / bloom.thresholdWidth, -bloom.threshold / bloom.thresholdWidth, largest, bias);
    this.tints = bloom.blurTints.map((tint) => new Vector3(...tint));
  }

  /** The targets' memory; they are allocated again when next drawn into. */
  free(): void {
    for (const { blurred, summed } of this.levels) { blurred.dispose(); summed.dispose(); }
  }

  /** Links the passes, bound to a target of the levels' format. */
  compile(renderer: WebGLRenderer): Promise<unknown> {
    const scene = new Scene();
    for (const material of this.materials) {
      const mesh = new Mesh(this.quad.geometry, material);
      mesh.frustumCulled = false;
      scene.add(mesh);
    }
    renderer.setRenderTarget(this.levels[0]!.blurred);
    const linked = renderer.compileAsync(scene, this.camera);
    renderer.setRenderTarget(null);
    return linked;
  }

  private draw(renderer: WebGLRenderer, material: ShaderMaterial, target: WebGLRenderTarget, width: number, height: number): void {
    target.viewport.set(0, 0, width, height);
    this.quad.material = material;
    renderer.setRenderTarget(target);
    renderer.render(this.scene, this.camera);
  }

  /** The size of a level's region. */
  private sizeOf(level: number): [number, number] {
    return [Math.max(1, this.region.x >> level), Math.max(1, this.region.y >> level)];
  }

  /**
   * Blooms the scene's light inside `aperture` into `first`, anchored at its
   * origin. False, with nothing drawn, where the aperture is too small to bloom.
   */
  render(renderer: WebGLRenderer, scene: Texture, aperture: Vector4): boolean {
    this.region.set(Math.floor(aperture.z / 4), Math.floor(aperture.w / 4));
    if (this.region.x < MIN_BLOOM_SIZE || this.region.y < MIN_BLOOM_SIZE) return false;
    const { levels, threshold, downsample, blur } = this;
    threshold.uniforms['sceneColor']!.value = scene;
    vec4(threshold, 'aperture').copy(aperture);
    this.draw(renderer, threshold, levels[0]!.blurred, ...this.sizeOf(0));

    levels.forEach(({ blurred, summed }, index) => {
      const [width, height] = this.sizeOf(index);
      if (index > 0) {
        const above = levels[index - 1]!.blurred;
        downsample.uniforms['source']!.value = above.texture;
        vec2(downsample, 'texel').set(1 / above.width, 1 / above.height);
        this.draw(renderer, downsample, blurred, width, height);
      }
      vec4(blur, 'texel').set(1 / blurred.width, 1 / blurred.height, width - 0.5, height - 0.5);
      for (const [from, to, x, y] of [[blurred, summed, 1, 0], [summed, blurred, 0, 1]] as const) {
        blur.uniforms['source']!.value = from.texture;
        vec2(blur, 'direction').set(x, y);
        this.draw(renderer, blur, to, width, height);
      }
    });

    // Up from the smallest: the two smallest levels take the last two weights, the
    // largest the first two, as the chain starts at a quarter of the screen.
    const one = new Vector3(1, 1, 1);
    for (let index = BLOOM_LEVELS - 2; index >= 0; index -= 1) {
      const { blurred, summed } = levels[index]!;
      const below = index === BLOOM_LEVELS - 2 ? levels[index + 1]!.blurred : levels[index + 1]!.summed;
      const material = index === 0 ? this.box : this.tent;
      const [belowWidth, belowHeight] = this.sizeOf(index + 1);
      material.uniforms['below']!.value = below.texture;
      material.uniforms['level']!.value = blurred.texture;
      vec4(material, 'belowPlace').set(
        0.5 / below.width, 0.5 / below.height, (belowWidth - 0.5) / below.width, (belowHeight - 0.5) / below.height,
      );
      vec2(material, 'levelTexel').set(1 / blurred.width, 1 / blurred.height);
      vec3(material, 'belowTint').copy(index === BLOOM_LEVELS - 2 ? this.tints[BLOOM_LEVELS]! : one);
      vec3(material, 'levelTint').copy(index === 0 ? this.tints[0]!.clone().add(this.tints[1]!) : this.tints[index + 1]!);
      this.draw(renderer, material, summed, ...this.sizeOf(index));
    }
    return true;
  }

  dispose(): void {
    this.free();
    for (const material of this.materials) material.dispose();
    this.scene.clear();
  }

  /** A lost context never reports a program linked. */
  loseContext(): void {
    for (const material of this.materials) material.dispose();
  }
}

export class MapScenePost {
  private readonly target = new WebGLRenderTarget(1, 1, {
    type: HalfFloatType, samples: MAP_SAMPLES, depthTexture: new DepthTexture(1, 1, UnsignedIntType), stencilBuffer: false,
  });
  /** The target's format in one pixel, for the first draws of a staged map. */
  private readonly warmTarget = new WebGLRenderTarget(1, 1, { type: HalfFloatType, samples: MAP_SAMPLES, stencilBuffer: false });
  private readonly fullscreen = new BufferGeometry()
    .setAttribute('position', new BufferAttribute(new Float32Array([-1, -1, 0, 3, -1, 0, -1, 3, 0]), 3));
  /** The scene's mean luminance in its last level, which three generates after each draw into it. */
  private readonly meterTarget = new WebGLRenderTarget(METER_SIZE, METER_SIZE, {
    type: HalfFloatType, format: RedFormat, depthBuffer: false, stencilBuffer: false, generateMipmaps: true,
    minFilter: NearestMipmapNearestFilter, magFilter: NearestFilter,
  });
  private readonly meter = pass(METER_FRAGMENT, {
    sceneColor: { value: this.target.texture }, aperture: { value: new Vector4() },
  }, { METER_SIZE: String(METER_SIZE) });
  /** Read by the bloom threshold and this pass. */
  private readonly exposure: Uniforms = {
    meter: { value: this.meterTarget.texture },
    exposureRange: { value: new Vector4() },
  };
  private readonly bloom = new MapSceneBloom(this.fullscreen, this.exposure);
  private readonly material = new ShaderMaterial({
    uniforms: {
      ...this.exposure,
      sceneColor: { value: this.target.texture },
      sceneDepth: { value: this.target.depthTexture },
      aperture: { value: new Vector4() },
      toneCurve: { value: new Vector4() },
      toneRange: { value: new Vector4() },
      bloomOn: { value: false },
      bloomColor: { value: this.bloom.first.texture },
      bloomPlace: { value: new Vector4() },
      bloomClamp: { value: new Vector2() },
      bloomMix: { value: new Vector4() },
      vignetteShape: { value: new Vector4() },
      vignetteTint: { value: new Vector4() },
      vignetteScale: { value: 1 },
      grade: { value: null },
      gradeRange: { value: new Vector3() },
    },
    defines: EXPOSURE_DEFINES,
    vertexShader: POST_VERTEX, fragmentShader: POST_FRAGMENT,
    // Depth is written only where it is tested; always passing, it is the map's depth.
    depthTest: true, depthFunc: AlwaysDepth, depthWrite: true,
  });
  private readonly scene = new Scene();
  private readonly meterScene = new Scene();
  private readonly camera = new OrthographicCamera();
  private readonly aperture = new Vector4();
  /** Whether the map adapts its exposure to the scene. */
  private metered = false;
  /** Whether the map has bloom. */
  private blooms = false;
  /** The map's colour correction table, one per renderer. */
  private grade: Data3DTexture | null = null;

  constructor() {
    for (const [scene, material] of [[this.scene, this.material], [this.meterScene, this.meter]] as const) {
      const quad = new Mesh(this.fullscreen, material);
      quad.frustumCulled = false;
      scene.add(quad);
    }
  }

  /** Light is blended in half floats; either extension makes them a render target. */
  static supported(has: (name: string) => boolean): boolean {
    return HDR_EXTENSIONS.some(has);
  }

  /** The drawing buffer's size, so that a pixel reads its own texel. */
  setSize(width: number, height: number): void {
    this.target.setSize(width, height);
    this.bloom.setSize(width, height);
  }

  /** The map's eye adaptation, tone curve, bloom, vignette and colour correction. */
  setPost({ tonemap, exposure, bloom, vignette, colorCorrection }: MapPost): void {
    const { p, q, r, s, u, scale, white, gain } = tonemapCurve(tonemap);
    vec4(this.material, 'toneCurve').set(p, q, r, s);
    vec4(this.material, 'toneRange').set(u, scale, white, gain);

    this.metered = exposure !== null;
    const range = this.exposure['exposureRange']!.value as Vector4;
    if (exposure === null) range.set(1, 1, 1, 0);
    else range.set(exposure.min, exposure.max, exposure.compensation, 1);

    this.blooms = bloom !== null;
    const bias = tonemap.scale / PRE_SCALE;
    if (bloom === null) this.bloom.free();
    else {
      this.bloom.set(bloom, bias);
      // CS2 blooms the exposed scene, so the blurred share carries no further exposure (VRF's PostProcessRenderer).
      const [add, screen, blur] = bloom.strengths;
      const largest = Math.max(add, screen, blur);
      vec4(this.material, 'bloomMix').set(1 - blur, PRE_SCALE * (blur + add) / largest, bias, screen / largest);
    }

    // A radius of zero turns the vignette off.
    if (vignette === null) vec4(this.material, 'vignetteShape').set(0, 0, 0, 0);
    else {
      const { center: [x, y], radius, feather, exponent, scale: kept, tint } = vignette;
      vec4(this.material, 'vignetteShape').set(x, y, radius, radius + feather);
      vec4(this.material, 'vignetteTint').set(...tint, exponent);
      this.material.uniforms['vignetteScale']!.value = kept;
    }

    this.grade?.dispose();
    this.grade = null;
    if (colorCorrection !== null) {
      const { size, texels } = colorCorrection;
      const grade = new Data3DTexture(texels, size, size, size);
      grade.minFilter = grade.magFilter = LinearFilter;
      grade.wrapS = grade.wrapT = grade.wrapR = ClampToEdgeWrapping;
      grade.needsUpdate = true;
      this.grade = grade;
    }
    this.material.uniforms['grade']!.value = this.grade;
    // Texel centres of the table (VRF's PostProcessRenderer); weight one, as only the master volume applies.
    const size = colorCorrection?.size ?? 1;
    vec3(this.material, 'gradeRange').set(1 - 1 / size, 0.5 / size, colorCorrection === null ? 0 : 1);
  }

  /** Runs `run` bound to one pixel of the target's format: programs are keyed by their output. */
  inWarmTarget(renderer: WebGLRenderer, run: () => void): void {
    renderer.setRenderTarget(this.warmTarget);
    run();
    renderer.setRenderTarget(null);
  }

  /** Links the pass, which draws to the canvas, the meter's when the map adapts and the bloom's when it blooms. */
  compile(renderer: WebGLRenderer): Promise<unknown> {
    const linked: Promise<unknown>[] = [renderer.compileAsync(this.scene, this.camera)];
    if (this.metered) {
      renderer.setRenderTarget(this.meterTarget);
      linked.push(renderer.compileAsync(this.meterScene, this.camera));
      renderer.setRenderTarget(null);
    }
    if (this.blooms) linked.push(this.bloom.compile(renderer));
    return Promise.all(linked);
  }

  /** Binds the target, in the aperture that the canvas has bound. */
  begin(renderer: WebGLRenderer): void {
    // The target has the canvas's size and the same aperture in it.
    renderer.getCurrentViewport(this.aperture);
    this.target.viewport.copy(this.aperture);
    this.target.scissor.copy(this.aperture);
    this.target.scissorTest = true;
    renderer.setRenderTarget(this.target);
  }

  /** Draws into the target, whose depth is then cleared unread. */
  renderUnresolved(renderer: WebGLRenderer, scene: Object3D, camera: Camera): void {
    // Three resolves the samples after every render; the skybox's depth is cleared unread.
    this.target.resolveDepthBuffer = false;
    renderer.render(scene, camera);
    this.target.resolveDepthBuffer = true;
  }

  /** Meters, blooms the target, then tonemaps it onto the canvas, depth included. */
  present(renderer: WebGLRenderer): void {
    vec4(this.material, 'aperture').copy(this.aperture);
    if (this.metered) {
      // The exposure of this very frame: a view is drawn again only when it changes.
      vec4(this.meter, 'aperture').copy(this.aperture);
      renderer.setRenderTarget(this.meterTarget);
      renderer.render(this.meterScene, this.camera);
    }
    const blooming = this.blooms && this.bloom.render(renderer, this.target.texture, this.aperture);
    this.material.uniforms['bloomOn']!.value = blooming;
    if (blooming) {
      // A canvas pixel's place in the first level, which a quarter of the aperture fills from its origin.
      const { width: w, height: h } = this.bloom.first;
      const { x, y, z: width, w: height } = this.aperture;
      vec4(this.material, 'bloomPlace').set(0.25 / w, 0.25 / h, -0.25 * x / w, -0.25 * y / h);
      vec2(this.material, 'bloomClamp').set((Math.floor(width / 4) - 0.5) / w, (Math.floor(height / 4) - 0.5) / h);
    }
    renderer.setRenderTarget(null);
    renderer.render(this.scene, this.camera);
  }

  /** A lost context never reports a program linked; disposed, the pass is no longer awaited. */
  loseContext(): void {
    this.material.dispose();
    this.meter.dispose();
    this.bloom.loseContext();
  }

  dispose(): void {
    this.target.dispose(); this.warmTarget.dispose(); this.meterTarget.dispose(); this.material.dispose(); this.meter.dispose();
    this.fullscreen.dispose(); this.bloom.dispose(); this.grade?.dispose();
    this.scene.clear(); this.meterScene.clear();
  }
}
