import { Vector2, Vector3, Vector4, type Texture } from 'three';
import {
  If, abs, clamp, cos, cross, dot, float, floor, fract, fwidth, int, ivec2, length, max, min,
  mix, normalize, pow, select, sin, smoothstep, texture, uniform, vec2, vec3,
} from 'three/tsl';
import type { Node, TextureNode, UniformNode } from 'three/webgpu';

import type { MapLayer, MapTexture, MapWetness, MapWetWeather } from '../../data/mapSceneBinary';

const WETNESS_CONFIG = {
  heightArrayEncoding: 'bc7',
  defaultWeather: { coverage: 1, drying: 0, rain: 1, ripples: 1, direction: 0 },
  legacyHorizonPower: 32.0,
  turnsToRadians: 6.28318530718,
  puddle: {
    overflowThreshold: 0.75,
    overflowScale: 4.0,
    fadeSlope: 20.0,
    mottleUvScale: 0.006,
    mottleUpSlope: 20.0,
    newBlendDepthBias: 0.65,
    newBlendSedimentScale: 12.0,
    minSoftness: 0.001,
    legacyEdgeHeightFactor: 0.8,
    legacyNormalMixScale: 4.0,
    reflectance: 0.035,
    scatterBase: 0.2,
    scatterFoamScale: 0.15,
  },
  darkening: {
    colorExponent: 0.25,
    roughnessScale: 8.0,
    darkenExponent: 1.3,
    darkenScale: 0.8,
    legacyPoolScale: 1.5,
    sparkleAddScale: 0.1,
  },
  ripples: {
    baseFlow: [-1.0, 0.2] as const,
    dryPhaseOffset: 80.0,
    acrossPhaseFactor: 0.1,
    coarseZFactor: 8.0,
    fineZFactor: 5.0,
    coarseUvScale: [0.02, 0.011] as const,
    fineUvScale: [0.036, 0.0162] as const,
    coarseTimeSpeed: 0.2,
    fineTimeSpeed: 0.15,
    fineWarpFactor: 0.05,
    blurSlope: 10.0,
    roughnessScale: 0.04,
    coarseOffsetScale: [0.1, 0.05] as const,
    fineOffsetScale: [0.052, 0.026] as const,
    blurAttenuation: 0.3,
  },
  rain: {
    uvScale: 0.12,
    timeScale: 6.5,
    uvTimeDrift: 0.02,
    dryRingRadiusScale: 3.0,
    coreRadiusScale: 6.0,
    cellHashDivisor: 0.1,
    cellHashMultiplier: 10.0,
    cellPhaseYBias: 0.2,
    cellPhaseScale: 8.0,
    puddlePulseFreq: 4.0,
    pulseThresholdScale: 0.2,
    dryPulseFactor: 0.25,
    waveRingFreq: 40.0,
    waveTimeFreq: 65.0,
    sparklePhaseOffset: 4.0,
    sparkleHeightFreq: 60.0,
    sparkleHeightAmp: 0.25,
    sparkleThresholdScale: 0.02,
    sparkleGain: 28.0,
    ringBlurSlope: 20.0,
    ringBlurMin: 0.25,
    dryWaveScale: 16.0,
    puddleWaveScale: 2.0,
    layers: [
      { r00: 0.9713, r01: -0.2377, r10: 0.2377, r11: 0.9713, scale: 0.6, timeOffset: 0 },
      { r00: 0.7518, r01: -0.6594, r10: 0.6594, r11: 0.7518, scale: 0.6661, timeOffset: 0.3167 },
      { r00: 0.3624, r01: -0.9320, r10: 0.9320, r11: 0.3624, scale: 0.7322, timeOffset: 0.6334 },
    ] as const,
  },
  puddleDiffuse: {
    normalMixFactor: 10.0,
    wrapBias: 0.2,
    wrapSlope: 4.0,
  },
  border: {
    legacyPaintScale: 10.0,
    newPaintScale: 5.0,
    overlapEpsilon: 0.001,
    widthAttenuation: 0.01,
    newTransitionMax: 4.0,
  },
} as const;

type RainLayerConfig = (typeof WETNESS_CONFIG.rain.layers)[number];

/** Matching height maps can share one sampler without transcoding or changing their UVs. */
export function heightArrayLayers(layers: readonly MapLayer[], textures: readonly MapTexture[]): readonly number[] {
  const groups = new Map<string, number[]>();
  for (const [index, { height }] of layers.entries()) {
    const tex = textures[height]!;
    if (tex?.encoding !== WETNESS_CONFIG.heightArrayEncoding) continue;
    const key = tex.mips.map(({ width, height: h }) => `${width}x${h}`).join('/');
    const group = groups.get(key);
    if (group) group.push(index);
    else groups.set(key, [index]);
  }
  return [...groups.values()].find((group) => group.length > 1) ?? [];
}

export interface BorderRoughnessBindings {
  readonly borderShape0: UniformNode<'vec4', Vector4>;
  readonly borderShape1: UniformNode<'vec4', Vector4>;
  readonly borderLayer0: UniformNode<'vec4', Vector4>;
  readonly borderLayer1: UniformNode<'vec4', Vector4>;
  readonly shapeValues: readonly [readonly [number, number, number, number], readonly [number, number, number, number]];
  readonly layerValues: readonly [readonly [number, number, number, number], readonly [number, number, number, number]];
}

export function bindBorderRoughness(layers: readonly MapLayer[]): BorderRoughnessBindings | null {
  const borders = [layers[1]?.borderRoughness, layers[2]?.borderRoughness];
  if (!borders.some(Boolean)) return null;
  const s0: readonly [number, number, number, number] = borders[0]
    ? [borders[0].roughness, borders[0].spread, borders[0].softness, borders[0].offset]
    : [0, 0, 0, 0];
  const s1: readonly [number, number, number, number] = borders[1]
    ? [borders[1].roughness, borders[1].spread, borders[1].softness, borders[1].offset]
    : [0, 0, 0, 0];
  const l0: readonly [number, number, number, number] = borders[0]
    ? [borders[0].layerAmount[0], borders[0].layerAmount[1], Number(borders[0].tintMask), 1]
    : [0, 0, 0, 0];
  const l1: readonly [number, number, number, number] = borders[1]
    ? [borders[1].layerAmount[0], borders[1].layerAmount[1], Number(borders[1].tintMask), 1]
    : [0, 0, 0, 0];
  return {
    borderShape0: uniform(new Vector4(...s0)),
    borderShape1: uniform(new Vector4(...s1)),
    borderLayer0: uniform(new Vector4(...l0)),
    borderLayer1: uniform(new Vector4(...l1)),
    shapeValues: [s0, s1],
    layerValues: [l0, l1],
  };
}

export interface WetnessHeightBinding {
  readonly texture: Texture;
  readonly textureNode: TextureNode;
  readonly sharedFromSurface: boolean;
  readonly uvSet: 0 | 1 | 2;
  readonly uvRow0: UniformNode<'vec3', Vector3>;
  readonly uvRow1: UniformNode<'vec3', Vector3>;
  readonly band: UniformNode<'vec2', Vector2>;
}

export interface WetnessBindings {
  readonly wetWavesTexture: Texture | null;
  readonly wetWaves: TextureNode | null;
  readonly wavesTextureIndex: number;
  readonly height: WetnessHeightBinding | null;
  readonly wetWeather: UniformNode<'vec4', Vector4>;
  readonly wetWindDirection: UniformNode<'float', number>;
  readonly wetDarkening: UniformNode<'vec3', Vector3>;
  readonly wetSediment: UniformNode<'vec4', Vector4>;
  readonly wetPuddle: UniformNode<'vec4', Vector4>;
  readonly wetEdge: UniformNode<'vec4', Vector4>;
  readonly wetHeightShape: UniformNode<'vec4', Vector4>;
  readonly wetAnimation: UniformNode<'vec2', Vector2>;
  readonly wetVerticalPuddles: UniformNode<'bool', boolean>;
  readonly needsProjected: boolean;
}

export function bindWetness(
  wetness: MapWetness | null | undefined,
  weather: MapWetWeather | null | undefined,
  loadTexture: (index: number, srgb: boolean) => Texture,
  existingSurfaceTextures?: ReadonlyMap<Texture, TextureNode>,
  packedWavesIndex?: number,
): WetnessBindings | null {
  const defaults = WETNESS_CONFIG.defaultWeather;
  if (!wetness || (weather?.coverage ?? defaults.coverage) <= 0 || (weather?.drying ?? defaults.drying) >= 1) return null;

  let height: WetnessHeightBinding | null = null;
  if (wetness.height !== null) {
    const h = wetness.height;
    const tex = loadTexture(h.texture, false);
    const sharedNode = existingSurfaceTextures?.get(tex);
    height = {
      texture: tex,
      textureNode: sharedNode ?? texture(tex),
      sharedFromSurface: sharedNode !== undefined,
      uvSet: h.uvSet,
      uvRow0: uniform(new Vector3(h.uv[0], h.uv[1], h.uv[2])),
      uvRow1: uniform(new Vector3(h.uv[3], h.uv[4], h.uv[5])),
      band: uniform(new Vector2(h.scale, h.zero)),
    };
  }

  const isPacked = packedWavesIndex !== undefined && wetness.waves === packedWavesIndex;
  const wavesTex = isPacked ? null : loadTexture(wetness.waves, false);

  return {
    wetWavesTexture: wavesTex,
    wetWaves: wavesTex === null ? null : texture(wavesTex),
    wavesTextureIndex: wetness.waves,
    height,
    wetWeather: uniform(new Vector4(
      weather?.coverage ?? defaults.coverage,
      weather?.drying ?? defaults.drying,
      weather?.rain ?? defaults.rain,
      weather?.ripples ?? defaults.ripples,
    )),
    wetWindDirection: uniform(weather?.direction ?? defaults.direction),
    wetDarkening: uniform(new Vector3(...wetness.darkening)),
    wetSediment: uniform(new Vector4(...wetness.sedimentTint, wetness.sedimentOpacity)),
    wetPuddle: uniform(new Vector4(wetness.puddleHeight, wetness.puddleStrength, wetness.puddleSoftness, wetness.puddleRoughness)),
    wetEdge: uniform(new Vector4(wetness.edgeSpread, wetness.edgeSoftness, wetness.edgeStrength, wetness.sheenStrength)),
    // The VFX material expression resolves the authored sediment height before the pixel shader.
    wetHeightShape: uniform(new Vector4(
      wetness.horizontalTolerance,
      wetness.underlyingHeightInfluence,
      Math.fround(wetness.sedimentHeight) * 2 - 1,
      wetness.adjustHeight ? 1 : 0,
    )),
    wetAnimation: uniform(new Vector2(wetness.rainStrength, wetness.rippleStrength)),
    wetVerticalPuddles: uniform(wetness.verticalPuddles),
    needsProjected: height?.uvSet === 0,
  };
}

function wetSat(x: Node<'float'>): Node<'float'> {
  return clamp(x, 0.0, 1.0);
}

/** Remaps a raw height texel into CS2 wetness puddle height space. */
export function tslWetLayerHeight(
  rawNode: Node<'float'>,
  bandNode: Node<'vec2'>,
  wetHeightShapeNode: Node<'vec4'>,
  newBlending: boolean,
): Node<'float'> {
  if (newBlending) {
    return rawNode.sub(bandNode.y).mul(bandNode.x).mul(wetHeightShapeNode.y).add(0.5);
  }
  const adjusted = max(float(0.0), rawNode.add(0.5).sub(bandNode.y).mul(bandNode.x));
  return select(wetHeightShapeNode.w.greaterThan(0.0), adjusted, rawNode);
}

/** Bilinear lookup into packed IBL table waves region (mirrors `sampleWetWaves` packed path). */
export function tslSamplePackedWetWaves(
  uvNode: Node<'vec2'>,
  regionNode: Node<'vec3'>,
  readEntry: (index: Node<'int'>) => Node<'vec4'>,
): Node<'vec4'> {
  const start = regionNode.x.toInt();
  const width = regionNode.y.toInt();
  const height = regionNode.z.toInt();
  const size = ivec2(width, height);
  const p = fract(uvNode).mul(vec2(regionNode.y, regionNode.z)).sub(0.5);
  const pf = floor(p);
  const a = ivec2(pf.x.toInt().add(width).mod(width), pf.y.toInt().add(height).mod(height));
  const b = ivec2(a.x.add(int(1)).mod(size.x), a.y.add(int(1)).mod(size.y));
  const f = fract(p);
  const texel = (coord: Node<'ivec2'>) => readEntry(start.add(coord.y.mul(width)).add(coord.x));
  const row0 = mix(texel(a), texel(ivec2(b.x, a.y)), f.x);
  const row1 = mix(texel(ivec2(a.x, b.y)), texel(b), f.x);
  return mix(row0, row1, f.y);
}

export interface ApplyMapWetnessParams {
  readonly wetness: WetnessBindings;
  readonly newBlending: boolean;
  readonly faceNormal: Node<'vec3'>;
  readonly sourcePosition: Node<'vec3'>;
  readonly paint: Node<'vec4'>;
  readonly wetHeight: Node<'float'>;
  readonly wetDarkeningStrength: Node<'float'>;
  readonly materialTime: Node<'float'>;
  readonly albedo: Node<'vec3'>;
  readonly normal: Node<'vec3'>;
  readonly roughness: Node<'float'>;
  readonly ao: Node<'float'>;
  readonly reflectance: Node<'float'>;
  readonly sampleWaves: (uv: Node<'vec2'>) => Node<'vec4'>;
}

export interface ApplyMapWetnessResult {
  readonly amount: Node<'float'>;
  readonly albedo: Node<'vec3'>;
  readonly normal: Node<'vec3'>;
  readonly ambientNormal: Node<'vec3'>;
  readonly scattering: Node<'float'>;
  readonly roughness: Node<'float'>;
  readonly ao: Node<'float'>;
  readonly reflectance: Node<'float'>;
}

function tslWetRainLayer(
  base: Node<'vec2'>,
  height: Node<'float'>,
  puddle: Node<'float'>,
  strength: Node<'float'>,
  materialTime: Node<'float'>,
  layer: RainLayerConfig,
  time: Node<'float'>,
): Node<'vec3'> {
  const rc = WETNESS_CONFIG.rain;
  const { r00, r01, r10, r11, scale } = layer;
  const rot = (v: Node<'vec2'>): Node<'vec2'> =>
    vec2(v.x.mul(r00).add(v.y.mul(r10)), v.x.mul(r01).add(v.y.mul(r11)));
  const strengthSq = max(strength.mul(strength), float(1e-6));
  const uvCoord = rot(base).mul(scale).add(time.mul(rc.uvTimeDrift));
  const cell = rot(fract(uvCoord).mul(2.0).sub(1.0));
  const radius = length(cell);
  const ring = wetSat(float(1.0).sub(radius.mul(mix(float(rc.dryRingRadiusScale), float(1.0), puddle))));
  const core = wetSat(float(1.0).sub(radius.mul(rc.coreRadiusScale)));
  const index = floor(fract(uvCoord.mul(rc.cellHashDivisor)).mul(rc.cellHashMultiplier));
  const phase = time.add(index.x.add(index.y.mul(float(rc.cellPhaseYBias).add(index.x))).mul(rc.cellPhaseScale));
  const pulse = wetSat(
    sin(ring.mul(mix(float(1.0), float(rc.puddlePulseFreq), puddle)).add(phase).mul(strength))
      .sub(float(1.0).sub(strengthSq.mul(rc.pulseThresholdScale).mul(mix(float(rc.dryPulseFactor), float(1.0), puddle))))
      .mul(2.0),
  ).mul(ring).div(strengthSq);
  const wave = cell.div(max(radius, float(1e-5)))
    .mul(cos(mix(float(1.0), ring.mul(rc.waveRingFreq).add(materialTime.mul(rc.waveTimeFreq)), puddle)));
  const sparkle = wetSat(
    sin(core.add(phase).add(rc.sparklePhaseOffset).add(sin(height.mul(rc.sparkleHeightFreq)).mul(rc.sparkleHeightAmp)).mul(strength))
      .sub(float(1.0).sub(strengthSq.mul(rc.sparkleThresholdScale)))
      .mul(2.0),
  ).mul(core).mul(rc.sparkleGain).div(strengthSq);
  const ringBlur = mix(float(2.0), float(rc.ringBlurMin), wetSat(fwidth(ring).mul(rc.ringBlurSlope)));
  const waveScale = ring.mul(ring).mul(ringBlur).mul(pulse).mul(mix(float(rc.dryWaveScale), float(rc.puddleWaveScale), puddle));
  return vec3(wave.mul(waveScale).negate(), sparkle);
}

/**
 * Port of ValveResourceFormat's `common/wetness.slang` (MIT) to pure TSL.
 * Evaluates puddles, rain impacts, wind-driven flow ripples, sediment, and darkening.
 */
export function tslApplyMapWetness(params: ApplyMapWetnessParams): ApplyMapWetnessResult {
  const {
    wetness, newBlending, faceNormal, sourcePosition, paint, wetHeight, wetDarkeningStrength,
    materialTime, sampleWaves,
  } = params;
  const {
    wetWeather, wetWindDirection, wetSediment, wetPuddle, wetEdge,
    wetHeightShape, wetAnimation, wetVerticalPuddles,
  } = wetness;
  const { puddle: puddleCfg, darkening: darkeningCfg, ripples: rippleCfg, rain: rainCfg } = WETNESS_CONFIG;

  const outAlbedo = params.albedo.toVar();
  const outNormal = params.normal.toVar();
  const outAmbientNormal = params.normal.toVar();
  const outScattering = float(0.0).toVar();
  const outRoughness = params.roughness.toVar();
  const outAo = params.ao.toVar();
  const outReflectance = params.reflectance.toVar();
  const outAmount = float(0.0).toVar();

  const paintAmount = paint.z;
  const enabledCond = newBlending
    ? paintAmount.greaterThan(0.0)
    : wetPuddle.y.add(wetEdge.w).greaterThan(0.0).and(paintAmount.greaterThan(0.0));

  // Sample waves and compute derivatives outside any conditional return if needed,
  // using WGSL-safe structure with uniform derivatives disabled via diagnostic.
  const sourceFace = vec3(faceNormal.x, faceNormal.z.negate(), faceNormal.y);
  const horizon = newBlending ? wetHeightShape.x : float(WETNESS_CONFIG.legacyHorizonPower);
  const up = pow(max(sourceFace.z, float(0.0)), horizon);
  const drying = wetSat(wetWeather.y.mul(2.0));
  const coverage = min(min(paintAmount, wetSat(wetWeather.x)), float(1.0).sub(wetSat(wetWeather.y.sub(0.5)).mul(2.0)));
  const overflow = wetSat(coverage.sub(puddleCfg.overflowThreshold));
  const level = coverage.add(overflow.mul(overflow).mul(puddleCfg.overflowScale));
  const fade = wetSat(level.mul(puddleCfg.fadeSlope));
  const mottle = sampleWaves(sourcePosition.xy.mul(puddleCfg.mottleUvScale)).a;
  const sheenBase = wetSat(
    level.mul(2.0).sub(mix(float(0.5), mottle, wetSat(up.mul(puddleCfg.mottleUpSlope))).mul(0.5))
      .sub(wetHeight.mul(0.5)).add(0.25),
  ).mul(wetEdge.w).mul(fade);

  const waterNormalSrc = vec3(0.0, 0.0, 1.0).toVar();
  const puddle = float(0.0).toVar();
  const amount = float(0.0).toVar();
  const edge = float(0.0).toVar();
  const sediment = float(0.0).toVar();
  const normalMix = float(0.0).toVar();
  const depth = float(0.0).toVar();
  const sheen = sheenBase.toVar();

  if (newBlending) {
    depth.assign(coverage.sub(wetHeight).sub(puddleCfg.newBlendDepthBias).add(wetPuddle.x));
    puddle.assign(wetSat(depth.div(max(wetPuddle.z, float(1e-4))).add(0.5)).mul(up).mul(fade));
    edge.assign(wetSat(depth.add(wetEdge.x).div(max(wetEdge.y, float(1e-4))).add(0.5)).mul(wetEdge.z).mul(fade));
    amount.assign(max(max(sheen.mul(float(1.0).sub(drying)), puddle), edge));
    sediment.assign(puddle.mul(wetSat(depth.mul(puddle).mul(wetSediment.a).mul(puddleCfg.newBlendSedimentScale))));
    normalMix.assign(puddle);
  } else {
    const puddleLevel = max(float(0.0), level.mul(select(wetVerticalPuddles, float(1.0), up)).sub(wetEdge.x));
    If(wetVerticalPuddles, () => {
      waterNormalSrc.assign(sourceFace);
    });
    const softness = max(float(puddleCfg.minSoftness), wetPuddle.z);
    puddle.assign(
      float(1.0).sub(smoothstep(
        puddleLevel.sub(max(paint.w, float(puddleCfg.minSoftness)).add(softness.mul(2.0))),
        puddleLevel.add(softness),
        wetHeight,
      )).mul(fade),
    );
    edge.assign(
      max(
        float(1.0).sub(smoothstep(level.mul(puddleCfg.legacyEdgeHeightFactor).sub(wetEdge.x), coverage, wetHeight)).mul(wetEdge.z).mul(fade),
        puddle,
      ).mul(wetPuddle.y),
    );
    depth.assign(coverage.sub(1.0).sub(wetHeight));
    sediment.assign(wetSat(depth.add(wetHeightShape.z)).mul(wetSediment.a).mul(puddle));
    sheen.assign(wetSat(sheen.add(puddle)));
    amount.assign(max(sheen.mul(float(1.0).sub(drying)), edge));
    normalMix.assign(wetSat(puddle.mul(wetPuddle.y).mul(puddleCfg.legacyNormalMixScale)));
  }

  const rainStrength = wetAnimation.x.mul(wetWeather.z).mul(wetWeather.z);
  const rippleStrength = wetAnimation.y.mul(wetWeather.w);
  const rippleRoughness = float(0.0).toVar();
  const foam = float(0.0).toVar();
  const sparkle = float(0.0).toVar();
  const animated = newBlending
    ? select(amount.greaterThan(0.5), float(1.0), float(0.0))
    : select(sheen.greaterThan(0.5), float(1.0), float(0.0));
  const rippling = newBlending
    ? animated.mul(select(puddle.greaterThan(0.0), float(1.0), float(0.0)))
    : animated;

  If(rippleStrength.greaterThan(0.0), () => {
    const angle = wetWindDirection.mul(WETNESS_CONFIG.turnsToRadians);
    const c = cos(angle);
    const s = sin(angle);
    const baseFlow = normalize(vec2(...rippleCfg.baseFlow));
    // GLSL mat2(c, s, -s, c) * v -> (c*vx - s*vy, s*vx + c*vy)
    const flow = vec2(c.mul(baseFlow.x).sub(s.mul(baseFlow.y)), s.mul(baseFlow.x).add(c.mul(baseFlow.y)));
    const side = cross(vec3(flow, 0.0), sourceFace).negate();
    const across = dot(sourcePosition, side);
    const dry = float(1.0).sub(paintAmount);
    const phaseBase = dot(sourcePosition.xy, flow).sub(dry.mul(dry).mul(rippleCfg.dryPhaseOffset));
    const phase = vec2(
      phaseBase.add(across.mul(rippleCfg.acrossPhaseFactor)).add(sourcePosition.z.mul(rippleCfg.coarseZFactor)),
      phaseBase.sub(across.mul(rippleCfg.acrossPhaseFactor)).add(sourcePosition.z.mul(rippleCfg.fineZFactor)),
    );
    const coarseUv = vec2(phase.x, across).mul(vec2(...rippleCfg.coarseUvScale));
    const coarseTexel = sampleWaves(coarseUv.add(vec2(materialTime.mul(rippleCfg.coarseTimeSpeed), 0.0))).xyz;
    const coarse = coarseTexel.xy.mul(2.0).sub(1.0);
    const coarseBlur = wetSat(length(fwidth(coarseUv)).mul(rippleCfg.blurSlope));
    const fineUv = vec2(phase.y, across).mul(vec2(...rippleCfg.fineUvScale)).add(coarse.mul(rippleCfg.fineWarpFactor));
    const fineTexel = sampleWaves(fineUv.add(vec2(materialTime.mul(rippleCfg.fineTimeSpeed), 0.0))).xyz;
    const fine = fineTexel.xy.mul(2.0).sub(1.0);
    const fineBlur = wetSat(length(fwidth(fineUv)).mul(rippleCfg.blurSlope));
    rippleRoughness.assign(rippleStrength.mul(rippleCfg.roughnessScale).mul(coarseBlur.add(fineBlur)).mul(rippling));
    foam.assign(paintAmount.mul(coarseTexel.z.add(fineTexel.z)).mul(up).mul(rippleStrength).mul(rippling));
    const offset = coarse.mul(vec2(...rippleCfg.coarseOffsetScale)).mul(mix(float(1.0), float(rippleCfg.blurAttenuation), coarseBlur))
      .add(fine.mul(vec2(...rippleCfg.fineOffsetScale)).mul(mix(float(1.0), float(rippleCfg.blurAttenuation), fineBlur)));
    const rippleXY = vec2(dot(flow, offset), dot(side.xy, offset)).mul(paintAmount.mul(rippleStrength)).mul(up.mul(rippling));
    waterNormalSrc.x.addAssign(rippleXY.x);
    waterNormalSrc.y.addAssign(rippleXY.y);
  });

  If(rainStrength.greaterThan(0.0), () => {
    const base = sourcePosition.xy.mul(rainCfg.uvScale);
    const time = materialTime.mul(rainCfg.timeScale);
    const [layer0, layer1, layer2] = rainCfg.layers;
    const rainSum = tslWetRainLayer(base, wetHeight, puddle, rainStrength, materialTime, layer0, time)
      .add(tslWetRainLayer(base, wetHeight, puddle, rainStrength, materialTime, layer1, time.add(layer1.timeOffset)))
      .add(tslWetRainLayer(base, wetHeight, puddle, rainStrength, materialTime, layer2, time.add(layer2.timeOffset)));
    const impact = rainSum.mul(up.mul(animated));
    waterNormalSrc.x.addAssign(impact.x);
    waterNormalSrc.y.addAssign(impact.y);
    sparkle.assign(impact.z);
  });

  const waterNormal = normalize(vec3(waterNormalSrc.x, waterNormalSrc.z, waterNormalSrc.y.negate()));
  const wetNormal = normalize(mix(outNormal, waterNormal, normalMix));
  const aliasing = length(fwidth(wetNormal)).mul(0.5);

  If(enabledCond, () => {
    const dryColor = max(outAlbedo, vec3(0.0));
    const darkenFactor = clamp(
      pow(dryColor, vec3(darkeningCfg.colorExponent)).mul(amount.mul(outRoughness).mul(darkeningCfg.roughnessScale)),
      0.0,
      1.0,
    ).mul(wetDarkeningStrength);
    const darkened = mix(outAlbedo, pow(dryColor, vec3(darkeningCfg.darkenExponent)).mul(darkeningCfg.darkenScale), darkenFactor);
    const smoothAmount = float(0.0).toVar();
    if (newBlending) {
      outAlbedo.assign(mix(darkened.mul(mix(float(1.0), outAo, puddle)), wetSediment.rgb, sediment));
      outAo.assign(mix(outAo, float(1.0), puddle));
      smoothAmount.assign(max(puddle, float(1.0).sub(outRoughness.mul(outRoughness)).mul(amount)));
    } else {
      const pooled = darkened
        .mul(mix(float(1.0), float(0.5), wetSat(puddle.mul(darkeningCfg.legacyPoolScale))))
        .mul(mix(float(1.0), outAo, edge))
        .mul(mix(float(1.0), float(1.0).sub(depth), sediment));
      const maskedSediment = sediment.mul(edge);
      outAlbedo.assign(mix(pooled, wetSediment.rgb, maskedSediment));
      outAo.assign(mix(outAo, float(1.0), edge));
      smoothAmount.assign(amount);
      sediment.assign(maskedSediment);
    }
    outAlbedo.assign(outAlbedo.mul(float(1.0).add(sparkle)).add(sparkle.mul(darkeningCfg.sparkleAddScale)));
    outRoughness.assign(wetSat(mix(outRoughness, wetPuddle.w, smoothAmount).add(rippleRoughness).add(aliasing)));
    outReflectance.assign(mix(outReflectance, float(puddleCfg.reflectance), amount));
    outAmbientNormal.assign(normalize(mix(outNormal, waterNormal, sediment)));
    outNormal.assign(wetNormal);
    const scatterBase = puddle.mul(float(puddleCfg.scatterBase).add(foam.mul(foam).mul(foam).mul(puddleCfg.scatterFoamScale)));
    outScattering.assign(newBlending ? scatterBase : scatterBase.mul(wetPuddle.y));
    outAmount.assign(amount);
  });

  return {
    amount: outAmount,
    albedo: outAlbedo,
    normal: outNormal,
    ambientNormal: outAmbientNormal,
    scattering: outScattering,
    roughness: outRoughness,
    ao: outAo,
    reflectance: outReflectance,
  };
}

/**
 * CS2 puddle diffuse transmission lobe: uses `wetNormal` for the water rim and
 * `ambientNormal` for the light reaching the submerged ground.
 */
export function tslPuddleDiffuse(
  ambientNormal: Node<'vec3'>,
  wetNormal: Node<'vec3'>,
  light: Node<'vec3'>,
  scattering: Node<'float'>,
): Node<'float'> {
  const pd = WETNESS_CONFIG.puddleDiffuse;
  const diffuse = max(dot(ambientNormal, light), float(0.0));
  const noL = dot(wetNormal, light);
  const amount = clamp(scattering, 0.0, 1.0);
  const grazing = float(1.0).sub(clamp(noL, 0.0, 1.0));
  const rim = grazing.mul(grazing);
  const transmission = clamp(mix(dot(mix(ambientNormal, wetNormal, float(pd.normalMixFactor)), light), float(1.0), amount), 0.0, 1.0);
  const water = float(0.5).add(diffuse.mul(0.5)).add(rim.mul(rim))
    .mul(clamp(noL.add(pd.wrapBias).mul(pd.wrapSlope), 0.0, 1.0))
    .mul(transmission);
  return select(scattering.greaterThan(0.0), mix(diffuse, water, amount), diffuse);
}

function tslBorderPaint(paint: Node<'float'>, scale: number): Node<'float'> {
  return clamp(paint.mul(scale), 0.0, 1.0).mul(clamp(float(1.0).sub(paint).mul(scale), 0.0, 1.0));
}

/** Legacy height-blend seam roughness/color border band (VRF `surface_height_blend.slang`). */
export function tslOldBorder(
  shape: Node<'vec4'>,
  layer: Node<'vec4'>,
  paint: Node<'float'>,
  below: Node<'vec3'>,
  above: Node<'vec3'>,
  softness: Node<'float'>,
  mask: Node<'float'>,
  tint: Node<'float'>,
): Node<'vec2'> {
  const { legacyPaintScale, overlapEpsilon } = WETNESS_CONFIG.border;
  const transition = tslBorderPaint(paint, legacyPaintScale);
  const lower = below.x.mul(below.y.add(shape.z)).add(below.z);
  const upper = above.x.mul(above.y.sub(shape.z)).add(above.z).sub(shape.z);
  const upperGrown = upper.add(shape.y.add(shape.w).mul(transition));
  const lowerGrown = lower.add(shape.y.sub(shape.w).mul(transition));
  const width = softness.add(shape.z);
  const upperOverlap = max(vec2(lower, upperGrown).sub(max(lower, upperGrown)).add(width), vec2(0.0));
  const lowerOverlap = max(vec2(lowerGrown, upper).sub(max(lowerGrown, upper)).add(width), vec2(0.0));
  const amount = upperOverlap.y.div(upperOverlap.x.add(upperOverlap.y).add(overlapEpsilon))
    .mul(lowerOverlap.x.add(overlapEpsilon).div(lowerOverlap.x.add(lowerOverlap.y).add(overlapEpsilon)));
  const scaled = clamp(layer.xy.mul(mask).mul(2.0), 0.0, 1.0).mul(mix(float(1.0), tint, layer.z)).mul(amount);
  return select(layer.w.equal(0.0), vec2(0.0), scaled);
}

/** New height-blend seam roughness/color border band (VRF `surface_height_blend.slang`). */
export function tslNewBorder(
  shape: Node<'vec4'>,
  layer: Node<'vec4'>,
  paint: Node<'float'>,
  difference: Node<'float'>,
  heightScale: Node<'float'>,
  softness: Node<'float'>,
  weight: Node<'float'>,
  mask: Node<'float'>,
  tint: Node<'float'>,
): Node<'vec2'> {
  const { newPaintScale, widthAttenuation, newTransitionMax } = WETNESS_CONFIG.border;
  const transition = tslBorderPaint(paint, newPaintScale);
  const spread = shape.y.mul(float(0.5).add(heightScale.mul(0.5))).mul(transition);
  const width = softness.add(shape.z);
  const band = float(1.0)
    .sub(smoothstep(spread.sub(width), spread.add(width), abs(difference.add(shape.w))))
    .mul(float(1.0).sub(clamp(width.div(max(shape.y, float(1e-5))).mul(widthAttenuation), 0.0, 1.0)));
  const layerAmount = clamp(layer.xy.mul(mask).mul(2.0), 0.0, 1.0);
  const amount = band
    .mul(clamp(transition.mul(mix(float(newTransitionMax), float(1.0), clamp(width.mul(0.5), 0.0, 1.0))), 0.0, 1.0))
    .mul(mix(layerAmount.x, layerAmount.y, weight))
    .mul(mix(float(1.0), tint, layer.z));
  return select(shape.y.lessThanEqual(0.0), vec2(0.0), vec2(amount));
}

/** Combines per-layer roughness with authored seam border roughness overrides. */
export function tslBorderRoughness(
  layerRoughness: Node<'vec3'>,
  weights: Node<'vec3'>,
  borderShape0: Node<'vec4'>,
  borderShape1: Node<'vec4'>,
  borderAmount2: Node<'vec2'>,
  borderAmount3: Node<'vec2'>,
): Node<'float'> {
  const share2 = select(weights.z.lessThan(1.0), weights.y.div(max(float(1.0).sub(weights.z), float(1e-5))), float(0.0));
  const first = mix(layerRoughness.xy, vec2(borderShape0.x), borderAmount2);
  const second = mix(vec2(mix(first.x, first.y, share2), layerRoughness.z), vec2(borderShape1.x), borderAmount3);
  return mix(second.x, second.y, weights.z);
}
