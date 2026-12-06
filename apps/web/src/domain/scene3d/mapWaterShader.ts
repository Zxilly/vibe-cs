/** CS2 1.42.0.1 csgo_water_fancy Vulkan 5c-2 and csgo_water Vulkan 19-4 in pure TSL. */
import { DataTexture, DepthTexture, Vector2, type Texture, type Vector3, type Vector4 } from 'three';
import {
  Break, Discard, If, Loop, abs, any, cameraPosition, cameraProjectionMatrix, cameraViewMatrix,
  clamp, cos, cross, dFdx, dFdy, dot, exp, float, floor, fract, fwidth, greaterThan, int, ivec2,
  length, lessThan, max, min, mix, normalize, pow, reflect, screenCoordinate, screenUV, select,
  sign, sin, sqrt, texture, textureLoad, textureSize, uniform, vec2, vec3, vec4,
} from 'three/tsl';
import type { Node, TextureNode, UniformArrayNode, UniformNode } from 'three/webgpu';

import type { BakedLocalLightUniforms, LocalShadowVisibilityFn } from './mapLocalLights';
import { tslBakedLocalLightsDetailed } from './mapLocalLights';

export const WATER_SHADER_KIND = {
  flow: 'flow',
  fancy: 'fancy',
} as const;
export type WaterShaderKind = (typeof WATER_SHADER_KIND)[keyof typeof WATER_SHADER_KIND];

const WATER_CONFIG = {
  luma: [0.2125, 0.7154, 0.0721] as const,
  flow: {
    phaseHashStep: 0.311,
    slopeMinBias: 0.1,
    refractionTintSlope: 3.5,
    fresnelExponent: 5.0,
    reflectionNormalMix: 0.02231119,
    reflectionRoughness: 0.9949874,
    reflectionEdgeOffset: 0.05,
    reflectionEdgeSlope: 20.0,
  },
  waves: {
    maxOctaves: 4,
    maxDistanceBias: 0.5,
    heightFeedbackScale: 3.0,
    octaveHeightScale: 0.01,
    octaveSlopeScale: 0.1,
    phaseOutputScale: 0.1,
    heightOutputScale: 60.0,
    baseWorldDivisor: 30.0,
    distanceDerivativeExponent: 0.1,
  },
  mirror: {
    debrisAlphaAttenuation: 0.75,
    foamAttenuation: 2.0,
    reflectanceBoost: 1.5,
  },
  blueNoise: {
    shiftOffset: [37, 17] as const,
    fallbackDotA: [0.06711056, 0.00583715] as const,
    fallbackDotB: [0.035119, 0.098514] as const,
    fallbackMultiplier: 52.9829189,
  },
  caustics: {
    octaves: 3,
    triplanarMix: 0.65,
    noiseSurfaceFactor: 0.0125,
    sharpnessBiasScale: 6.0,
    worldDivisor: 30.0,
    minOctaveWeight: 0.1,
    maxOctaveWeight: 0.4,
    sharpnessPowerScale: 5.0,
    chromaRgb: [1.25, -0.25, -1.0] as const,
    chromaDerivativeScale: 200.0,
    glowScale: 8.0,
    glowPower: 2.5,
    depthFadeScale: 0.05,
    strengthScale: 0.1,
    edgeLumaPower: 0.2,
    edgeThreshold: 0.1,
    edgeChromaRgb: [2.5, 0.0, -2.0] as const,
    edgeDistanceFalloff: 200.0,
    edgeBoostScale: 0.1,
  },
  ssr: {
    maxSteps: 64,
    pitchThreshold: 0.75,
    pitchSlope: 4.0,
    grazingStepMultiplier: 20.0,
    normalXyStretch: 6.0,
    viewNormalYzStretch: 2.0,
    stepGrowth: 1.15,
    progressPower: 4.0,
    screenTopFade: 8.0,
    spreadDivisor: 256.0,
    tapOffset: 1.0 / 512.0,
    tapWeightSum: 9.0,
  },
  surface: {
    leanUpBias: 0.25,
    sourceToMeters: 0.01,
    lumaMax: 0.4,
    lumaDepthAdjust: -0.03,
    bedNormalNoise: 0.05,
    edgeShapeLiftBias: 1.2,
    edgeShapeDepthSlope: 8.0,
    shoreDepthOffset: 0.02,
    pulseTimeRate: 3.0,
    pulseModRate: 0.5,
    pulseModAmp: 0.1,
    wavePulseFreq: 0.07,
    secondPulseFreq: 0.06,
    foamSecondaryScale: 0.731,
    foamNoiseAmp: 0.125,
    foamWaveHeightScale: 0.008,
    strongSlopeScale: 3.0,
    shoreWidthRange: [60.0, 120.0] as const,
    shoreDepthFade: 0.025,
    shoreDepthFwidthScale: 1000.0,
    shoreDistanceScale: 0.002,
    shoreNormalStrength: 0.6,
    refractionNoiseScale: 0.002,
    refractionDepthSlope: 10.0,
    refractionGamma: 1.1,
    cubeMaxMip: 6.0,
    cubeDistanceClamp: 0.35,
    specularDistanceScale: 0.0005,
    glintHighPowerFactor: 10.0,
    glintBaseWeight: 0.1,
    debrisGlintScale: 0.05,
    oilFresnelScale: 20.0,
    oilAlphaScale: 8.0,
    oilTimeRate: 0.1,
    oilSaturation: 0.75,
    oilDistanceScale: 0.005,
    oilDepthSlope: 5.0,
    submergedDarkening: 0.75,
    srgbInvGamma: 1.0 / 2.2,
  },
} as const;

const WATER_LUMA = vec3(...WATER_CONFIG.luma);

const PLACEHOLDER_OPAQUE_COLOR = new DataTexture(new Uint8Array([0, 0, 0, 255]), 1, 1);
const PLACEHOLDER_OPAQUE_DEPTH = new DepthTexture(1, 1);

export interface WaterOpaqueSceneUniforms {
  readonly tOpaqueColor: TextureNode;
  readonly tOpaqueDepth: TextureNode;
  readonly uScreenSize: UniformNode<'vec2', Vector2>;
  readonly uCameraNearFar: UniformNode<'vec2', Vector2>;
  readonly hasOpaqueScene: UniformNode<'bool', boolean>;
}

export function createWaterOpaqueSceneUniforms(): WaterOpaqueSceneUniforms {
  return {
    tOpaqueColor: texture(PLACEHOLDER_OPAQUE_COLOR),
    tOpaqueDepth: texture(PLACEHOLDER_OPAQUE_DEPTH),
    uScreenSize: uniform(new Vector2(1, 1)),
    uCameraNearFar: uniform(new Vector2(1, 2)),
    hasOpaqueScene: uniform(false),
  };
}

export interface WaterSharedUniforms {
  readonly wavesMap: TextureNode;
  readonly wavesTexture: Texture;
  readonly waterTime: UniformNode<'float', number>;
  readonly waterColumn: UniformNode<'vec4', Vector4>; // offline depth, native depth cap, fog strength, decay strength
  readonly waterOptics: UniformNode<'vec2', Vector2>;
  readonly waterBody: UniformNode<'vec3', Vector3>;   // fog shadow, darkening, Source units per world unit
  readonly fogColor: UniformNode<'vec3', Vector3>;
  readonly waterGlint: UniformNode<'vec4', Vector4>;
  readonly waterRefractionLimit: UniformNode<'float', number>;
}

export interface WaterFlowUniforms extends WaterSharedUniforms {
  readonly kind: typeof WATER_SHADER_KIND.flow;
  readonly waterFlowMap: TextureNode;
  readonly waterNoiseMap: TextureNode;
  readonly waterFlowScale: UniformNode<'vec4', Vector4>;
  readonly waterFlowTiming: UniformNode<'vec4', Vector4>;
  readonly waterFlowBump: UniformNode<'vec4', Vector4>;
  readonly waterFlowDepth: UniformNode<'vec2', Vector2>;
  readonly waterRefractionTint: UniformNode<'vec3', Vector3>;
  readonly waterFlowReflectionDirection: UniformNode<'vec3', Vector3>;
  readonly waterFlowReflection: UniformNode<'vec4', Vector4>;
}

export interface WaterFoamUniforms {
  readonly waterFoamMap: TextureNode;
  readonly waterFoamShape: UniformNode<'vec3', Vector3>;
  readonly waterFoamRange: UniformNode<'vec2', Vector2>;
  readonly waterFoamColor: UniformNode<'vec3', Vector3>;
}

export interface WaterDebrisNormalUniforms {
  readonly waterDebrisNormalMap: TextureNode;
  readonly waterDebrisNormalStrength: UniformNode<'float', number>;
}

export interface WaterCausticsUniforms {
  readonly waterCausticShape: UniformNode<'vec4', Vector4>;
  readonly waterCausticLight: UniformNode<'vec2', Vector2>;
  readonly waterCausticsTint: UniformNode<'vec3', Vector3>;
  readonly waterTriplanarCaustics: UniformNode<'bool', boolean>;
}

export interface WaterSsrUniforms {
  readonly waterSSRSteps: UniformNode<'int', number>;
  readonly waterSSRTrace: UniformNode<'vec4', Vector4>;
  readonly waterSSRBoost: UniformNode<'vec2', Vector2>;
}

export interface WaterDebrisUniforms {
  readonly debrisMap: TextureNode;
  readonly debrisShape: UniformNode<'vec4', Vector4>;
  readonly debrisTint: UniformNode<'vec3', Vector3>;
}

export interface WaterSkyboxFadeUniforms {
  readonly waterFadeBounds: UniformNode<'vec4', Vector4>;
  readonly waterFadeRange: UniformNode<'float', number>;
}

export interface WaterFancyUniforms extends WaterSharedUniforms {
  readonly kind: typeof WATER_SHADER_KIND.fancy;
  readonly waveOctave: UniformArrayNode<'vec4'>;
  readonly waveOffset: UniformArrayNode<'vec2'>;
  readonly waveOffsetData: Vector2[];
  readonly waveIterations: UniformNode<'int', number>;
  readonly waveShape: UniformNode<'vec4', Vector4>;
  readonly waterRoughness: UniformNode<'vec2', Vector2>;
  readonly decayColor: UniformNode<'vec3', Vector3>;
  readonly waterWaveOptics: UniformNode<'vec4', Vector4>;
  readonly waterSurface: UniformNode<'vec4', Vector4>;
  readonly waterCubeRoughness: UniformNode<'vec2', Vector2>;
  readonly waterSpecular: UniformNode<'vec4', Vector4>;
  readonly waterBlueNoise: TextureNode;
  readonly ssr: WaterSsrUniforms | null;
  readonly debris: WaterDebrisUniforms | null;
  readonly debrisNormal: WaterDebrisNormalUniforms | null;
  readonly foam: WaterFoamUniforms | null;
  readonly caustics: WaterCausticsUniforms | null;
  readonly skyboxFade: WaterSkyboxFadeUniforms | null;
}

export type WaterShaderUniforms = WaterFlowUniforms | WaterFancyUniforms;

function waterSat(x: Node<'float'>): Node<'float'> {
  return clamp(x, 0.0, 1.0);
}

function waterSourceXY(world: Node<'vec3'>): Node<'vec2'> {
  return vec2(world.x, world.z.negate());
}

function waterToWorld(source: Node<'vec3'>): Node<'vec3'> {
  return vec3(source.x, source.z, source.y.negate());
}

function waterViewDepth(depth: Node<'float'>, nearFar: Node<'vec2'>): Node<'float'> {
  return nearFar.x.mul(nearFar.y).div(max(mix(nearFar.y, nearFar.x, depth), float(1e-6)));
}

function waterDepthAt(opaqueScene: WaterOpaqueSceneUniforms, uv: Node<'vec2'>): Node<'float'> {
  return waterViewDepth(opaqueScene.tOpaqueDepth.sample(uv).level(float(0)).r, opaqueScene.uCameraNearFar);
}

function mat4Col(matrix: Node<'mat4'>, index: number): Node<'vec4'> {
  return (matrix as unknown as { element(i: number): Node<'vec4'> }).element(index);
}

function waterBed(uv: Node<'vec2'>, depth: Node<'float'>): Node<'vec3'> {
  // WebGPU screen UV has (0,0) at top-left; map back to clip NDC where +Y is up.
  const proj = cameraProjectionMatrix;
  const proj2 = mat4Col(proj, 2);
  const ndc = vec2(uv.x.mul(2.0).sub(1.0), float(1.0).sub(uv.y.mul(2.0))).add(proj2.xy);
  const ray = vec3(ndc.div(vec2(mat4Col(proj, 0).x, mat4Col(proj, 1).y)), -1.0);
  // row-vector * mat3(viewMatrix) === transpose(mat3(viewMatrix)) * ray (view -> world)
  const v0 = mat4Col(cameraViewMatrix, 0).xyz;
  const v1 = mat4Col(cameraViewMatrix, 1).xyz;
  const v2 = mat4Col(cameraViewMatrix, 2).xyz;
  const worldRay = vec3(dot(ray, v0), dot(ray, v1), dot(ray, v2));
  return cameraPosition.add(worldRay.mul(depth));
}

function worldDirToView(dir: Node<'vec3'>): Node<'vec3'> {
  return cameraViewMatrix.mul(vec4(dir, 0.0)).xyz;
}

/** Flow-map dual-phase water normal (`csgo_water 19-4`). */
export function tslWaterFlowNormal(
  sourceXY: Node<'vec2'>,
  meshUv: Node<'vec2'>,
  flow: WaterFlowUniforms,
): Node<'vec3'> {
  const { phaseHashStep, slopeMinBias } = WATER_CONFIG.flow;
  const world = sourceXY.mul(flow.waterFlowScale.x).mul(vec2(1.0, -1.0));
  const base = world.mul(flow.waterFlowScale.z);
  const flowVec = flow.waterFlowMap.sample(meshUv.mul(flow.waterFlowScale.y)).xy.mul(2.0).sub(1.0);
  const clock = flow.waterTime.mul(flow.waterFlowTiming.x).div(flow.waterFlowTiming.y.mul(2.0))
    .add(flow.waterNoiseMap.sample(world.mul(flow.waterFlowScale.w)).y.mul(flow.waterFlowBump.x));
  const phase = fract(clock);
  const second = clock.add(0.5);
  const travel = flowVec.mul(flow.waterFlowTiming.z);
  const firstNormal = flow.wavesMap.sample(base.add(floor(clock).mul(phaseHashStep)).add(travel.mul(phase))).wy;
  const secondNormal = flow.wavesMap.sample(base.add(floor(second).mul(phaseHashStep)).add(0.5).add(travel.mul(fract(second)))).wy;
  const blend = pow(abs(phase.mul(2.0).sub(1.0)), flow.waterFlowTiming.w);
  const rawSlope = mix(firstNormal, secondNormal, blend).mul(2.0).sub(1.0)
    .mul(dot(flowVec, flowVec).add(slopeMinBias).mul(flow.waterFlowBump.y));
  const slopeLenSq = dot(rawSlope, rawSlope);
  const slope = select(slopeLenSq.greaterThan(1.0), normalize(rawSlope), rawSlope);
  return vec3(slope, sqrt(waterSat(float(1.0).sub(dot(slope, slope)))));
}

export interface WaterWavesResult {
  readonly slope: Node<'vec2'>;
  readonly phase: Node<'vec2'>;
  readonly height: Node<'float'>;
}

/** Multi-octave fancy water wave height/slope/phase feedback loop (`csgo_water_fancy 5c-2`). */
export function tslWaterWaves(
  base: Node<'vec2'>,
  normalXY: Node<'vec2'>,
  roughness: Node<'float'>,
  distanceFactor: Node<'float'>,
  fancy: WaterFancyUniforms,
): WaterWavesResult {
  const wc = WATER_CONFIG.waves;
  const heightOffset = vec2(0.0).toVar();
  const phase = vec2(0.0).toVar();
  const slope = vec2(0.0).toVar();
  const height = float(0.0).toVar();
  const bias = clamp(distanceFactor, 0.0, wc.maxDistanceBias).negate();

  Loop({ start: int(0), end: int(wc.maxOctaves), type: 'int', condition: '<' }, ({ i }) => {
    If(i.greaterThanEqual(fancy.waveIterations), () => {
      Break();
    });
    const oct = fancy.waveOctave.element(i);
    const offset = fancy.waveOffset.element(i);
    const scale = oct.xy;
    const weight = mix(oct.z, fancy.waveShape.x.mul(roughness), oct.w);
    const waveUv = base.add(heightOffset.mul(wc.heightFeedbackScale)).add(phase).div(scale).add(offset);
    const wave = fancy.wavesMap.sample(waveUv).bias(bias).xyz.sub(0.5);
    const octaveHeight = wave.z.mul(weight).mul(length(scale)).mul(wc.octaveHeightScale);
    const octaveSlope = wave.xy.mul(2.0).mul(min(vec2(1.0), vec2(scale.y, scale.x).div(scale))).mul(weight.mul(wc.octaveSlopeScale));
    heightOffset.addAssign(normalXY.mul(octaveHeight).mul(fancy.waterWaveOptics.x).mul(roughness));
    phase.addAssign(octaveSlope.mul(fancy.waveShape.y).mul(scale).mul(fancy.waveShape.z));
    slope.addAssign(octaveSlope);
    height.addAssign(octaveHeight);
  });

  return { slope, phase: phase.mul(wc.phaseOutputScale), height: height.mul(roughness).mul(wc.heightOutputScale) };
}

/** Authored clear-water vs floating debris Fresnel reflectance (`csgo_water_fancy 5c-2`). */
export function tslWaterMirror(
  noV: Node<'float'>,
  debrisWeight: Node<'float'>,
  debrisAlpha: Node<'float'>,
  foam: Node<'float'>,
  waterGlint: Node<'vec4'>,
): Node<'float'> {
  const { debrisAlphaAttenuation, foamAttenuation, reflectanceBoost } = WATER_CONFIG.mirror;
  const r = mix(waterGlint.x, waterGlint.w, debrisWeight);
  return r.add(float(1.0).sub(r).mul(pow(float(1.0).sub(noV), waterGlint.y)))
    .mul(float(1.0).sub(debrisAlpha.mul(debrisAlphaAttenuation)).sub(foam.mul(foamAttenuation)))
    .mul(reflectanceBoost);
}

function tslWaterNoise(
  blueNoise: TextureNode,
  screenSize: Node<'vec2'> | null,
): Node<'vec2'> {
  const { shiftOffset, fallbackDotA, fallbackDotB, fallbackMultiplier } = WATER_CONFIG.blueNoise;
  const size = (max as unknown as (a: Node<'uvec2'>, b: Node<'ivec2'>) => Node<'ivec2'>)(
    textureSize(blueNoise, int(0)) as unknown as Node<'uvec2'>,
    ivec2(1, 1),
  );
  const rawX = screenCoordinate.x.toInt();
  const rawY = screenSize !== null
    ? screenSize.y.toInt().sub(int(1)).sub(screenCoordinate.y.toInt())
    : screenCoordinate.y.toInt();
  const pixel = ivec2(rawX, rawY);
  const wx = pixel.x.mod(size.x).add(size.x).mod(size.x);
  const wy = pixel.y.mod(size.y).add(size.y).mod(size.y);
  const wrapped = ivec2(wx, wy);
  const shifted = ivec2(wx.add(int(shiftOffset[0])).mod(size.x), wy.add(int(shiftOffset[1])).mod(size.y));
  const sampled = vec2(
    textureLoad(blueNoise, wrapped, int(0)).r,
    textureLoad(blueNoise, shifted, int(0)).r,
  );
  const pf = vec2(float(pixel.x), float(pixel.y));
  const fallback = fract(
    fract(vec2(dot(pf, vec2(...fallbackDotA)), dot(pf, vec2(...fallbackDotB)))).mul(fallbackMultiplier),
  );
  return mix(fallback, sampled, select(size.x.greaterThan(int(1)), float(1.0), float(0.0)));
}

/** Underwater chromatic caustics over captured opaque scene beds (`csgo_water_fancy 5c-2`). */
export function tslWaterCaustics(
  bedColor: Node<'vec3'>,
  bed: Node<'vec3'>,
  surface: Node<'vec3'>,
  bedNormal: Node<'vec3'>,
  roughness: Node<'float'>,
  noise: Node<'float'>,
  debrisBlock: Node<'float'>,
  sunDirection: Node<'vec3'>,
  sunColor: Node<'vec3'>,
  fancy: WaterFancyUniforms,
  caustics: WaterCausticsUniforms,
): Node<'vec3'> {
  const cc = WATER_CONFIG.caustics;
  const lit = waterSat(dot(bedColor, WATER_LUMA).sub(caustics.waterCausticLight.y).mul(float(2.0).add(caustics.waterCausticLight.y)));
  const direction = sunDirection.toVar();
  If(caustics.waterTriplanarCaustics, () => {
    const n = abs(bedNormal);
    const axis = select(
      n.y.greaterThan(max(n.x, n.z)),
      vec3(0.0, 1.0, 0.0),
      select(n.z.lessThan(n.x), vec3(0.0, 1.0, -1.0), vec3(1.0, 1.0, 0.0)),
    );
    direction.assign(mix(direction, axis, float(cc.triplanarMix)));
  });
  const target = mix(
    bed.add(direction.mul(direction.y.mul(surface.y.sub(bed.y)))),
    surface,
    waterSat(noise.mul(noise).mul(fancy.waterColumn.z).mul(cc.noiseSurfaceFactor)),
  );
  const distanceToBed = length(target.sub(bed)).mul(fancy.waterBody.z);
  const relativeDepth = distanceToBed.div(max(caustics.waterCausticShape.w, float(1e-4)));
  const falloff = waterSat(float(1.0).sub(relativeDepth));
  const sharpness = caustics.waterCausticShape.z.mul(falloff);
  const bias = float(1.0).sub(sharpness).mul(cc.sharpnessBiasScale);
  const base = waterSourceXY(target).mul(fancy.waterBody.z.div(cc.worldDivisor).mul(caustics.waterCausticShape.x));
  const warp = vec2(0.0).toVar();
  Loop({ start: int(0), end: int(cc.octaves), type: 'int', condition: '<' }, ({ i }) => {
    const scale = fancy.waveOctave.element(i).xy;
    const tap = fancy.wavesMap.sample(base.add(warp).div(scale).add(fancy.waveOffset.element(i))).bias(bias).xy.sub(0.5);
    warp.addAssign(tap.mul(0.5).mul(caustics.waterCausticShape.y).mul(vec2(1.0).add(scale)).mul(float(0.25).add(relativeDepth)));
  });
  const field = float(0.0).toVar();
  Loop({ start: int(0), end: int(cc.octaves), type: 'int', condition: '<' }, ({ i }) => {
    const oct = fancy.waveOctave.element(i);
    const scale = oct.xy;
    const h = fancy.wavesMap.sample(base.add(warp).div(scale).add(fancy.waveOffset.element(i))).bias(bias).z;
    const weight = clamp(mix(oct.z, fancy.waveShape.x.mul(roughness), oct.w), cc.minOctaveWeight, cc.maxOctaveWeight);
    field.addAssign(pow(max(h, float(0.0)), sharpness.mul(cc.sharpnessPowerScale)).mul(weight).mul(float(1.0).add(field.mul(2.0))).mul(falloff).mul(sharpness).mul(2.0));
  });
  const depthTerm = field.mul(float(1.0).sub(waterSat(debrisBlock.mul(2.0))));
  const chroma = vec3(1.0).add(
    vec3(...cc.chromaRgb).mul(clamp(dFdx(depthTerm).mul(cc.chromaDerivativeScale), -1.0, 1.0)).mul(waterSat(float(1.0).sub(depthTerm.mul(3.0)))),
  );
  const causticGlow = pow(max(vec3(0.001), chroma.mul(depthTerm)).mul(cc.glowScale), vec3(cc.glowPower));
  const baseIntensity = lit.mul(waterSat(distanceToBed.mul(cc.depthFadeScale))).mul(falloff);
  const intensity = select(
    caustics.waterTriplanarCaustics,
    baseIntensity,
    baseIntensity.mul(waterSat(dot(bedNormal, direction))),
  );
  const result = bedColor.mul(
    vec3(1.0).add(causticGlow.mul(intensity).mul(sunColor).mul(caustics.waterCausticsTint).mul(caustics.waterCausticLight.x.mul(cc.strengthScale))),
  );
  const luma = pow(max(float(0.0), dot(result, WATER_LUMA)), float(cc.edgeLumaPower));
  const edge = clamp(dFdx(luma), -1.0, 1.0).sub(clamp(dFdy(luma), -1.0, 1.0));
  const edgeMask = select(abs(edge).greaterThan(cc.edgeThreshold), float(1.0), float(0.0));
  return result.mul(
    vec3(1.0).add(
      vec3(...cc.edgeChromaRgb).mul(sign(edge)).mul(edgeMask)
        .mul(waterSat(float(cc.edgeDistanceFalloff).div(max(length(surface.sub(cameraPosition)).mul(fancy.waterBody.z), float(1e-4)))))
        .mul(cc.edgeBoostScale),
    ),
  );
}

/** Screen-space reflections for fancy water (`csgo_water_fancy 5c-2`). */
export function tslWaterSSR(
  fallback: Node<'vec3'>,
  surface: Node<'vec3'>,
  n: Node<'vec3'>,
  noV: Node<'float'>,
  distanceFactor: Node<'float'>,
  noise: Node<'float'>,
  fancy: WaterFancyUniforms,
  ssr: WaterSsrUniforms,
  opaqueScene: WaterOpaqueSceneUniforms,
): Node<'vec3'> {
  const sc = WATER_CONFIG.ssr;
  const project = (pos: Node<'vec3'>): Node<'vec2'> => {
    const clip = cameraProjectionMatrix.mul(vec4(pos, 1.0));
    const ndc = clip.xy.div(max(abs(clip.w), float(1e-6)));
    return vec2(ndc.x.mul(0.5).add(0.5), float(0.5).sub(ndc.y.mul(0.5)));
  };

  const result = fallback.toVar();
  const position = cameraViewMatrix.mul(vec4(surface, 1.0)).xyz.toVar();
  const cameraPitch = mat4Col(cameraViewMatrix, 1).z;
  const pitchWeight = waterSat(float(sc.pitchThreshold).sub(cameraPitch).mul(sc.pitchSlope));
  const stepCount = float(ssr.waterSSRSteps).mul(pitchWeight).toInt();
  const jitter = noise.sub(0.5).mul(2.0).mul(ssr.waterSSRTrace.y);
  const thickness = ssr.waterSSRTrace.z.add(jitter);
  const stepSize = ssr.waterSSRTrace.x.add(jitter)
    .div(float(1.0).add(distanceFactor.mul(2.0)))
    .mul(mix(float(sc.grazingStepMultiplier), float(1.0), noV))
    .div(fancy.waterBody.z)
    .toVar();
  // CS2 5c-2 stretches the wave normal 6x in XY and 2x in view-space Y/Z for SSR only.
  const viewNormal = worldDirToView(normalize(vec3(n.x.mul(sc.normalXyStretch), n.y, n.z.mul(sc.normalXyStretch))));
  const ray = normalize(reflect(normalize(position), normalize(viewNormal.mul(vec3(1.0, sc.viewNormalYzStretch, sc.viewNormalYzStretch)))));
  const previousUv = project(position).toVar();
  const previousGap = float(0.0).toVar();

  Loop({ start: int(1), end: int(sc.maxSteps), type: 'int', condition: '<=' }, ({ i }) => {
    If(i.greaterThan(stepCount), () => {
      Break();
    });
    stepSize.mulAssign(sc.stepGrowth);
    position.addAssign(ray.mul(stepSize));
    If(position.z.greaterThanEqual(0.0), () => {
      Break();
    });
    const hitUv = project(position);
    If(any(lessThan(hitUv, vec2(0.0))).or(any(greaterThan(hitUv, vec2(1.0)))), () => {
      Break();
    });
    const gap = position.z.negate().sub(waterDepthAt(opaqueScene, hitUv));
    If(gap.greaterThanEqual(0.0).and(gap.lessThan(thickness.mul(stepSize))), () => {
      const denom = gap.sub(previousGap);
      const fraction = select(gap.equal(previousGap), float(0.0), waterSat(gap.div(max(abs(denom), float(1e-6)))));
      const refinedUv = mix(hitUv, previousUv, fraction);
      const progress = float(i).sub(fraction).div(max(float(stepCount), float(1.0)));
      const confidence = waterSat(float(1.0).sub(pow(progress, float(sc.progressPower))))
        .mul(waterSat(refinedUv.y.mul(sc.screenTopFade)))
        .mul(waterSat(pitchWeight.mul(2.0)));
      const spread = progress.negate().div(sc.spreadDivisor);
      const taps = opaqueScene.tOpaqueColor.sample(refinedUv.add(vec2(spread, spread))).rgb.mul(4.0)
        .add(opaqueScene.tOpaqueColor.sample(refinedUv.add(vec2(sc.tapOffset, spread))).rgb.mul(2.0))
        .add(opaqueScene.tOpaqueColor.sample(refinedUv.add(vec2(spread, sc.tapOffset))).rgb.mul(2.0))
        .add(opaqueScene.tOpaqueColor.sample(refinedUv.add(vec2(sc.tapOffset, sc.tapOffset))).rgb);
      const hitBase = taps.div(sc.tapWeightSum);
      const hit = hitBase.add(
        normalize(hitBase.add(0.001))
          .mul(max(float(0.0), dot(hitBase, WATER_LUMA).sub(ssr.waterSSRBoost.x)))
          .mul(ssr.waterSSRBoost.y),
      );
      result.assign(mix(fallback, hit.mul(ssr.waterSSRTrace.w), confidence));
      Break();
    });
    previousUv.assign(hitUv);
    previousGap.assign(gap);
  });

  return result;
}

export interface ShadeWaterParams {
  readonly water: WaterShaderUniforms;
  readonly skyCopy: boolean;
  readonly opaqueScene: WaterOpaqueSceneUniforms | null;
  readonly worldPos: Node<'vec3'>;
  readonly fragDepth: Node<'float'>;
  readonly mapUv: Node<'vec2'>;
  readonly paint: Node<'vec4'>;
  readonly bakedLighting: Node<'vec4'>;
  readonly shadowMapSample: Node<'vec4'> | null;
  readonly sunDirection: Node<'vec3'>;
  readonly sunColor: Node<'vec3'>;
  readonly sunVisibilityFn: (baked: Node<'float'>, noL: Node<'float'>, normal: Node<'vec3'>) => Node<'float'>;
  readonly pointLightingFn: (normal: Node<'vec3'>) => Node<'vec3'>;
  readonly localLights: BakedLocalLightUniforms | null;
  readonly localShadowVisibility?: LocalShadowVisibilityFn;
  readonly localReflection: {
    readonly sampleLocalReflection: (worldPos: Node<'vec3'>, dir: Node<'vec3'>, roughness: Node<'float'>) => Node<'vec3'>;
    readonly sampleMapSky: (dir: Node<'vec3'>, lod: Node<'float'>) => Node<'vec3'>;
    readonly mapHasSky: Node<'bool'>;
    readonly mapSkyMaxLod: Node<'float'>;
    readonly skyIntensity: Node<'vec3'>;
  } | null;
  readonly fogTransferFn: ((worldPos: Node<'vec3'>, eye: Node<'vec3'>) => Node<'vec4'>) | null;
  readonly tonemapFn: (hdr: Node<'vec3'>) => Node<'vec3'>;
  readonly mapOutputLinear: Node<'bool'>;
}

/** Shades either `csgo_water` (flow) or `csgo_water_fancy` (waves/refraction/foam/debris/caustics/SSR). */
export function tslShadeWater(params: ShadeWaterParams): Node<'vec4'> {
  const {
    water, skyCopy, opaqueScene, worldPos, fragDepth, mapUv, paint, bakedLighting,
    shadowMapSample, sunDirection, sunColor, sunVisibilityFn, pointLightingFn,
    localLights, localShadowVisibility, localReflection, fogTransferFn, tonemapFn, mapOutputLinear,
  } = params;

  if (water.kind === WATER_SHADER_KIND.flow) {
    const fc = WATER_CONFIG.flow;
    const normal = tslWaterFlowNormal(waterSourceXY(worldPos).mul(water.waterBody.z), mapUv, water);
    const n = waterToWorld(normal);
    const view = normalize(cameraPosition.sub(worldPos));
    const column = water.waterColumn.x.toVar();
    const refracted = vec3(0.0).toVar();
    const hasScene = opaqueScene !== null ? opaqueScene.hasOpaqueScene : null;

    if (opaqueScene !== null) {
      const suv = screenUV;
      If(opaqueScene.hasOpaqueScene, () => {
        column.assign(worldPos.y.sub(waterBed(suv, waterDepthAt(opaqueScene, suv)).y).mul(water.waterBody.z));
      });
    }

    const depth = waterSat(
      column.sub(water.waterFlowBump.w).add(water.waterFlowDepth.x)
        .div(max(water.waterFlowDepth.y.sub(water.waterFlowDepth.x), float(1e-4))),
    );

    if (opaqueScene !== null) {
      const suv = screenUV;
      If(opaqueScene.hasOpaqueScene, () => {
        const offset = suv.sub(normal.xy.mul(water.waterFlowBump.z.mul(depth))).toVar();
        If(opaqueScene.tOpaqueDepth.sample(offset).level(float(0)).r.lessThan(fragDepth), () => {
          offset.assign(suv);
        });
        refracted.assign(opaqueScene.tOpaqueColor.sample(offset).rgb);
      });
    }

    const noL = max(float(0.0), dot(n, sunDirection));
    const bakedFog = water.fogColor.mul(
      bakedLighting.rgb.add(pointLightingFn(n)).add(sunColor.mul(noL.mul(sunVisibilityFn(bakedLighting.a, noL, n)))),
    );
    const tint = mix(vec3(1.0), water.waterRefractionTint, waterSat(depth.mul(fc.refractionTintSlope)));
    const colour = mix(refracted.mul(tint), bakedFog, depth).toVar();
    const fresnel = mix(water.waterGlint.x, float(1.0), pow(float(1.0).sub(waterSat(dot(view, n))), float(fc.fresnelExponent)));
    const reflected = reflect(view.negate(), n);

    if (localReflection !== null) {
      const ray = normalize(mix(n, reflected, float(fc.reflectionNormalMix)));
      colour.addAssign(
        localReflection.sampleLocalReflection(worldPos, ray, float(fc.reflectionRoughness))
          .mul(waterSat(depth.mul(2.0)))
          .mul(fresnel.mul(waterSat(depth.sub(fc.reflectionEdgeOffset).mul(fc.reflectionEdgeSlope)))),
      );
    }

    colour.addAssign(
      water.waterFlowReflection.rgb.mul(
        pow(waterSat(dot(water.waterFlowReflectionDirection, reflected.negate())), water.waterFlowReflection.w),
      ),
    );
    colour.assign(clamp(colour, 0.0, 1.0));
    if (fogTransferFn !== null) {
      const air = fogTransferFn(worldPos, cameraPosition);
      colour.assign(colour.mul(air.a).add(air.rgb));
    }
    const alpha = hasScene !== null ? select(hasScene, float(1.0), depth) : depth;
    return vec4(tonemapFn(colour), alpha);
  }

  // Fancy water (`csgo_water_fancy 5c-2`)
  const surf = WATER_CONFIG.surface;
  const view = normalize(cameraPosition.sub(worldPos));
  const sourceXY = waterSourceXY(worldPos).mul(water.waterBody.z);
  const viewXY = waterSourceXY(view);
  const up = max(view.y, float(0.0));
  const lean = viewXY.div(up.add(surf.leanUpBias));
  const liftRay = skyCopy
    ? vec3(0.0)
    : vec3(view.x.div(max(up, float(0.0001))), sqrt(up), view.z.div(max(up, float(0.0001))));
  const planeOffset = water.waterOptics.x.mul(water.waterBody.z);
  const base = sourceXY.add(waterSourceXY(liftRay).mul(float(0.5).sub(planeOffset))).div(WATER_CONFIG.waves.baseWorldDivisor);
  const dx = dFdx(base);
  const dy = dFdy(base);
  const distanceFactor = pow(max(dot(dx, dx), dot(dy, dy)), float(WATER_CONFIG.waves.distanceDerivativeExponent)).mul(0.5).mul(water.waterWaveOptics.y);
  const roughness = max(float(0.0), mix(water.waterRoughness.x, water.waterRoughness.y, paint.r));
  const waves = tslWaterWaves(base, lean, roughness, distanceFactor, water);
  const random = tslWaterNoise(water.waterBlueNoise, opaqueScene !== null ? opaqueScene.uScreenSize : null);
  const noise = random.sub(0.5);

  const unshifted = vec3(0.0).toVar();
  const columnAdjustment = float(0.0).toVar();
  const column = (skyCopy ? float(1.0) : water.waterColumn.x.mul(surf.sourceToMeters)).toVar();
  const bedNormal = vec3(0.0, 1.0, 0.0).toVar();
  const edgeShape = water.waterWaveOptics.w.toVar();
  const surfaceVs = float(0.0).toVar();
  const rawDepth = float(1.0).toVar();

  if (opaqueScene !== null) {
    const suv = screenUV;
    surfaceVs.assign(cameraViewMatrix.mul(vec4(worldPos, 1.0)).z);
    rawDepth.assign(opaqueScene.tOpaqueDepth.sample(suv).level(float(0)).r);
    const bed = waterBed(suv, waterViewDepth(rawDepth, opaqueScene.uCameraNearFar));
    If(opaqueScene.hasOpaqueScene, () => {
      unshifted.assign(opaqueScene.tOpaqueColor.sample(suv).level(float(0)).rgb);
      const luma = clamp(dot(unshifted, WATER_LUMA), 0.0, surf.lumaMax);
      columnAdjustment.assign(luma.mul(surf.lumaDepthAdjust));
      column.assign(max(surfaceVs.add(waterViewDepth(rawDepth, opaqueScene.uCameraNearFar)), float(0.0)).mul(water.waterBody.z).mul(surf.sourceToMeters).add(columnAdjustment));
      const shapedBed = bed.add(liftRay.mul(luma.div(water.waterBody.z)));
      const gradient = cross(dFdx(shapedBed), dFdy(shapedBed));
      If(dot(gradient, gradient).greaterThan(0.0), () => {
        bedNormal.assign(normalize(gradient));
      });
      bedNormal.x.addAssign(noise.x.mul(surf.bedNormalNoise));
      bedNormal.z.addAssign(noise.y.mul(surf.bedNormalNoise));
      edgeShape.mulAssign(waterSat(float(surf.edgeShapeLiftBias).sub(bedNormal.y.mul(float(1.0).sub(waterSat(column.mul(up).mul(surf.edgeShapeDepthSlope)))))));
    });
  }

  const shoreDepth = max(float(0.0), column.sub(surf.shoreDepthOffset));
  const depthTerm = max(float(0.0), column.mul(up));
  const foamSurface = worldPos.add(liftRay.mul(mix(float(0.5), waves.height, edgeShape.mul(0.5)).sub(planeOffset).div(water.waterBody.z)));
  const pulse = water.waterTime.mul(surf.pulseTimeRate).add(sin(water.waterTime.mul(surf.pulseModRate)).mul(surf.pulseModAmp));
  const bedXY = waterSourceXY(foamSurface).mul(water.waterBody.z);
  const wavePulse = vec2(sin(pulse.add(bedXY.y.mul(surf.wavePulseFreq))), cos(pulse.add(bedXY.x.mul(surf.wavePulseFreq))));
  const slope = waves.slope.mul(roughness).mul(2.0).mul(water.waveShape.w).mul(mix(float(1.0), float(2.0), distanceFactor)).toVar();

  const debrisCover = float(0.0).toVar();
  const debrisWeight = float(0.0).toVar();
  const debrisAlpha = float(0.0).toVar();
  const submerged = float(0.0).toVar();
  const debrisHeight = float(0.0).toVar();
  const submergedCover = float(0.0).toVar();
  const debrisColor = vec3(0.0).toVar();
  const debrisUv = vec2(0.0).toVar();
  const debrisThreshold = float(1.0).toVar();
  const wobble = waves.phase.mul(water.waterSurface.y);
  const wobbleBlend = waterSat(shoreDepth.mul(4.0));

  if (water.debris !== null) {
    const d = water.debris;
    const debrisPaint = max(float(0.0), mix(d.debrisShape.x, d.debrisShape.y, paint.b));
    const debrisBase = bedXY.div(d.debrisShape.z);
    const debrisDepth = pow(max(depthTerm, float(0.0)), float(1.5));
    debrisUv.assign(mix(
      debrisBase,
      debrisBase.add(wobble.mul(float(1.0).sub(debrisPaint)))
        .sub(lean.mul(float(1.0).add(sin(depthTerm.mul(50.0)).mul(4.0).mul(waterSat(float(0.1).sub(debrisDepth)))).mul(debrisDepth).mul(0.1)))
        .add(wavePulse.mul(float(0.1).add(depthTerm).mul(0.02))),
      wobbleBlend,
    ));
    const debrisSample = d.debrisMap.sample(debrisUv).bias(debrisDepth.mul(3.0));
    debrisAlpha.assign(debrisSample.a);
    debrisHeight.assign(debrisSample.a.sub(0.5).mul(2.0));
    debrisThreshold.assign(float(1.0).sub(debrisPaint.mul(waterSat(float(1.4).sub(depthTerm.div(mix(float(1.0), float(0.4), debrisSample.a)))))));
    debrisCover.assign(waterSat(debrisSample.a.sub(debrisThreshold).mul(d.debrisShape.w)));
    submerged.assign(max(float(0.0), debrisDepth.mul(2.0).sub(debrisHeight)));
    debrisWeight.assign(waterSat(float(1.0).sub(submerged.mul(10.0))).mul(debrisCover));
    debrisColor.assign(debrisSample.rgb.mul(float(0.5).add(debrisWeight.mul(0.5))).mul(d.debrisTint));
  }

  const foamField = float(0.0).toVar();
  const foam = float(0.0).toVar();
  const foamSlope = vec2(0.0).toVar();
  const foamColor = vec3(0.0).toVar();

  if (water.foam !== null) {
    const fm = water.foam;
    const foamPaint = max(float(0.0), mix(fm.waterFoamRange.x, fm.waterFoamRange.y, paint.g));
    const foamBase = bedXY.div(fm.waterFoamShape.x);
    const foamWobble = foamBase.add(waves.phase.mul(fm.waterFoamShape.z.mul(0.5).mul(float(1.0).sub(foamPaint))));
    const rippleWeight = float(0.05).add(depthTerm);
    const blend = waterSat(shoreDepth.mul(10.0));
    const a = fm.waterFoamMap.sample(mix(foamBase, foamWobble.add(wavePulse.mul(rippleWeight.mul(0.03))), blend));
    const secondPulse = vec2(sin(pulse.add(bedXY.y.mul(surf.secondPulseFreq))), cos(pulse.add(bedXY.x.mul(surf.secondPulseFreq))));
    const foamBaseYX = vec2(foamBase.y, foamBase.x);
    const foamWobbleYX = vec2(foamWobble.y, foamWobble.x);
    const b = fm.waterFoamMap.sample(mix(foamBaseYX.mul(surf.foamSecondaryScale), foamWobbleYX.mul(surf.foamSecondaryScale).add(secondPulse.mul(rippleWeight.mul(0.02))), blend));
    const foamMask = waterSat(max(a.b, b.b).add(sin(random.x).mul(surf.foamNoiseAmp)));
    foamField.assign(waterSat(foamPaint.mul(float(1.0).add(waves.height.mul(surf.foamWaveHeightScale)))));
    foam.assign(waterSat(foamField.mul(foamMask).mul(0.25).add(waterSat(foamField.sub(float(1.0).sub(foamMask))).mul(0.75)).sub(debrisWeight)));
    foamSlope.assign(select(b.b.greaterThan(a.b), b.xy, a.xy).sub(0.5));
    foamColor.assign(fm.waterFoamColor.mul(float(1.0).add(foam.mul(0.5))));
  }

  const mixedHeight = mix(waves.height, waves.height.mul(0.5).add(debrisHeight), debrisWeight);
  const surface = worldPos.add(liftRay.mul(mix(float(0.5), mixedHeight, edgeShape).sub(planeOffset).div(water.waterBody.z)));
  if (opaqueScene !== null) {
    If(opaqueScene.hasOpaqueScene, () => {
      surfaceVs.assign(cameraViewMatrix.mul(vec4(surface, 1.0)).z);
      column.assign(max(surfaceVs.add(waterViewDepth(rawDepth, opaqueScene.uCameraNearFar)), float(0.0)).mul(water.waterBody.z).mul(surf.sourceToMeters).add(columnAdjustment));
    });
  }

  slope.mulAssign(float(1.0).add(waterSat(float(0.2).sub(column)).mul(8.0)));
  if (water.debrisNormal !== null) {
    const dn = water.debrisNormal;
    slope.addAssign(
      dn.waterDebrisNormalMap.sample(debrisUv).xy.sub(0.5).mul(vec2(1.0, -1.0))
        .mul(dn.waterDebrisNormalStrength.mul(debrisWeight).mul(1.5)),
    );
  }
  slope.assign(slope.add(foamSlope.mul(foam)).mul(vec2(1.0).add(noise.mul(2.0).mul(water.waterWaveOptics.z))));
  const strongSlope = slope.mul(surf.strongSlopeScale);
  const n = waterToWorld(vec3(slope, sqrt(float(1.0).sub(waterSat(dot(slope, slope)))))).toVar();
  const strongNormal = waterToWorld(vec3(strongSlope, sqrt(float(1.0).sub(waterSat(dot(strongSlope, strongSlope)))))).toVar();

  if (opaqueScene !== null) {
    If(opaqueScene.hasOpaqueScene, () => {
      const width = mix(float(surf.shoreWidthRange[0]), float(surf.shoreWidthRange[1]), bedNormal.y);
      const shoreNormal = waterSat(
        waterSat(float(1.0).div(width).sub(column).mul(width))
          .add(waterSat(float(surf.shoreDepthFade).sub(column).mul(8.0)))
          .sub(fwidth(rawDepth).mul(surf.shoreDepthFwidthScale)),
      ).div(float(1.0).add(length(worldPos.sub(cameraPosition)).mul(water.waterBody.z).mul(surf.shoreDistanceScale))).mul(surf.shoreNormalStrength);
      n.assign(normalize(mix(n, bedNormal, shoreNormal)));
      strongNormal.assign(normalize(mix(strongNormal, bedNormal, shoreNormal)));
    });
  }

  const transmitted = vec3(0.0).toVar();
  if (opaqueScene !== null) {
    const suv = screenUV;
    If(opaqueScene.hasOpaqueScene, () => {
      const strongXY = waterSourceXY(strongNormal);
      const projected = vec2(dot(strongXY, vec2(viewXY.y.negate(), viewXY.x)), dot(strongXY, viewXY).negate());
      const offset = projected.add(noise.mul(vec2(1.0, -1.0)).mul(water.waterColumn.z.mul(surf.refractionNoiseScale)))
        .mul(min(water.waterRefractionLimit, column)).toVar();
      const displaced = waterDepthAt(opaqueScene, suv.add(offset));
      offset.mulAssign(waterSat(max(surfaceVs.add(displaced), float(0.0)).mul(water.waterBody.z).mul(surf.sourceToMeters).add(columnAdjustment).mul(surf.refractionDepthSlope)));
      const refractionUv = suv.add(offset);
      const viewDepth = waterDepthAt(opaqueScene, refractionUv);
      column.assign(max(surfaceVs.add(viewDepth), float(0.0)).mul(water.waterBody.z).mul(surf.sourceToMeters).add(columnAdjustment));
      const halfPixel = vec2(0.5).div(opaqueScene.uScreenSize);
      const refractedColor = opaqueScene.tOpaqueColor.sample(clamp(refractionUv, halfPixel, vec2(1.0).sub(halfPixel))).rgb;
      transmitted.assign(pow(max(refractedColor, vec3(0.0)), vec3(surf.refractionGamma)).mul(water.waterBody.y));
      const refractedBed = waterBed(refractionUv, viewDepth);
      if (water.debris !== null) {
        const d = water.debris;
        const submergedUv = waterSourceXY(refractedBed).mul(water.waterBody.z).div(d.debrisShape.z)
          .add(wobble.mul(debrisThreshold).sub(lean.mul(submerged).mul(0.1)).add(wavePulse.mul(0.004)).mul(wobbleBlend));
        const bedGap = foamSurface.y.sub(refractedBed.y).mul(water.waterBody.z);
        const underwater = d.debrisMap.sample(submergedUv).bias(bedGap.mul(0.05)).a;
        submergedCover.assign(waterSat(underwater.sub(debrisThreshold.mul(0.9)).sub(debrisCover).mul(1.1)));
      }
      if (water.caustics !== null) {
        transmitted.assign(
          tslWaterCaustics(transmitted, refractedBed, surface, bedNormal, roughness, random.x, submergedCover, sunDirection, sunColor, water, water.caustics),
        );
      }
    });
  }

  const depth = min(water.waterColumn.y, column);
  const decay = exp(water.decayColor.sub(1.0).mul(water.waterColumn.w).mul(depth));
  const fogStrength = max(float(0.0), water.waterColumn.z);
  const fog = float(1.0).sub(exp(fogStrength.negate().mul(depth))).add(foamField.sub(waterSat(random.x).mul(0.25)).mul(0.1));
  const body = mix(water.fogColor, foamColor, foamField.mul(0.1)).mul(mix(decay, vec3(1.0), waterSat(fogStrength.mul(0.04))));
  const through = waterSat(float(1.0).sub(debrisCover).add(submerged)).mul(waterSat(float(1.0).sub(foam.mul(4.0)))).mul(float(1.0).sub(fog));
  const opacity = waterSat(debrisCover.add(foam));
  const noV = waterSat(dot(view, strongNormal));
  const mirror = tslWaterMirror(noV, debrisWeight, opacity, foam, water.waterGlint);
  const noL = max(dot(n, sunDirection), float(0.0));
  const sunVisible = sunVisibilityFn(bakedLighting.a, noL, n);
  const direct = sunColor.mul(sunVisible.mul(noL)).toVar();

  if (localLights !== null) {
    // Barn/local lights add to the direct diffuse sum; csgo_water_fancy overwrites their specular.
    If(localLights.mapLocalLightCount.greaterThan(int(0)), () => {
      const local = tslBakedLocalLightsDetailed(
        worldPos,
        n,
        roughness,
        vec3(0.0),
        localLights,
        localShadowVisibility,
        { viewDirectionNode: view, directShadowMaskNode: shadowMapSample ?? vec4(0.0) },
      );
      direct.addAssign(local.diffuse);
    });
  }

  const total = bakedLighting.rgb.add(pointLightingFn(n)).add(direct);
  const albedo = mix(mix(body.mul(fog).mul(water.waterBody.x), foamColor, foam), debrisColor, waterSat(debrisCover.sub(submerged)));
  const colour = mix(total.mul(albedo), transmitted.mul(decay), through).toVar();
  colour.assign(mix(
    colour,
    body.mul(4.0).mul(bakedLighting.rgb),
    fog.mul(waterSat(float(1.0).sub(opacity).add(submerged))).mul(float(1.0).sub(water.waterBody.x)),
  ));

  const specular = mix(water.waterGlint.z, water.waterGlint.w.mul(8.0), debrisCover).mul(mix(float(2.0), float(0.2), waterSat(roughness)));
  const distanceToEye = length(surface.sub(cameraPosition)).mul(water.waterBody.z);
  const specularNormal = normalize(mix(n, strongNormal, water.waterSpecular.x.mul(float(1.0).add(distanceToEye.mul(surf.specularDistanceScale)))));
  const alignment = waterSat(dot(reflect(view.negate(), specularNormal), sunDirection));
  const glintBase = pow(alignment, specular).mul(surf.glintBaseWeight).add(pow(alignment, specular.mul(surf.glintHighPowerFactor)));
  const glint = glintBase.add(max(float(0.0), glintBase.sub(float(1.0).sub(water.waterSpecular.y))).mul(water.waterSpecular.z));
  colour.addAssign(direct.mul(sunColor).mul(glint).mul(mix(float(1.0), water.waterGlint.w.mul(surf.debrisGlintScale), debrisCover)).mul(mirror));

  const cubeMip = sqrt(dot(mix(water.waterCubeRoughness, vec2(1.0), clamp(distanceFactor, 0.0, surf.cubeDistanceClamp)), vec2(0.5))).mul(surf.cubeMaxMip);
  const reflected = bakedLighting.rgb.toVar();
  if (localReflection !== null) {
    const direction = reflect(view.negate(), n);
    reflected.assign(localReflection.sampleLocalReflection(worldPos, direction, cubeMip.div(surf.cubeMaxMip)));
    If(localReflection.mapHasSky.and(direction.y.greaterThan(0.0)), () => {
      const sky = localReflection.sampleMapSky(direction, cubeMip.mul(localReflection.mapSkyMaxLod.div(surf.cubeMaxMip)))
        .div(max(localReflection.skyIntensity, vec3(1.0)));
      reflected.assign(mix(reflected, sky, sunVisible));
    });
  }
  reflected.mulAssign(dot(bakedLighting.rgb, WATER_LUMA).mul(water.waterSurface.z).mul(water.waterSurface.w));
  if (water.ssr !== null && opaqueScene !== null) {
    If(opaqueScene.hasOpaqueScene, () => {
      reflected.assign(tslWaterSSR(reflected, surface, n, noV, distanceFactor, random.x, water, water.ssr!, opaqueScene));
    });
  }

  if (water.debris !== null) {
    const fresnel = pow(float(1.0).sub(noV), water.waterGlint.y);
    const hue = fract(fresnel.mul(surf.oilFresnelScale).add(debrisAlpha.sub(0.5).mul(surf.oilAlphaScale)).add(water.waterTime.mul(surf.oilTimeRate)));
    const oil = clamp(abs(fract(vec3(hue).add(vec3(0.0, 2.0 / 3.0, 1.0 / 3.0))).mul(6.0).sub(3.0)).sub(1.0), 0.0, 1.0).mul(surf.oilSaturation);
    const film = waterSat(submerged.mul(surf.oilFresnelScale)).mul(water.waterSpecular.w)
      .div(float(1.0).add(distanceToEye.mul(surf.oilDistanceScale)))
      .mul(waterSat(float(1.0).sub(depthTerm.mul(surf.oilDepthSlope))));
    reflected.assign(mix(reflected, reflected.mul(oil), film));
  }

  colour.assign(mix(
    colour.mul(mix(vec3(1.0), bakedLighting.rgb.mul(surf.submergedDarkening), waterSat(submergedCover.mul(4.0)).mul(float(1.0).sub(fog)))),
    reflected,
    waterSat(mirror),
  ));

  if (fogTransferFn !== null) {
    const air = fogTransferFn(worldPos, cameraPosition);
    colour.assign(colour.mul(air.a).add(air.rgb));
  }

  if (water.skyboxFade !== null) {
    const authoredUv = sourceXY.sub(water.skyboxFade.waterFadeBounds.xy).mul(water.skyboxFade.waterFadeBounds.zw);
    const extent = abs(authoredUv.mul(2.0).sub(1.0));
    const fade = waterSat(float(1.0).sub(max(extent.x, extent.y)).div(max(water.skyboxFade.waterFadeRange, float(1e-5))));
    If(fade.lessThan(random.x), () => {
      Discard();
    });
  }

  const outColor = vec4(0.0, 0.0, 0.0, 1.0).toVar();
  const computeFallback = () => {
    if (skyCopy) {
      outColor.assign(vec4(tonemapFn(colour), 1.0));
    } else {
      const keep = waterSat(through.mul(water.waterBody.y).mul(dot(decay, WATER_LUMA)).mul(float(1.0).sub(waterSat(mirror))));
      const alpha = float(1.0).sub(keep);
      const outAlpha = select(mapOutputLinear, alpha, float(1.0).sub(pow(max(keep, float(0.0)), float(surf.srgbInvGamma))));
      outColor.assign(vec4(tonemapFn(colour.div(max(alpha, float(0.001)))), outAlpha));
    }
  };

  if (opaqueScene !== null) {
    If(opaqueScene.hasOpaqueScene, () => {
      const edgeNoise = water.debris !== null ? debrisAlpha.mul(2.0).sub(1.0) : random.x.mul(2.0).sub(1.0);
      const shoreline = waterSat(water.waterSurface.x.mul(depth).add(waterSat(foam)).add(edgeNoise).sub(0.5));
      outColor.assign(vec4(tonemapFn(mix(unshifted, colour, shoreline)), 1.0));
    }).Else(() => {
      computeFallback();
    });
  } else {
    computeFallback();
  }

  return outColor;
}
