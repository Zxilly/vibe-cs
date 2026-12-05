import { t } from '@lingui/core/macro';

import {
  type AssetTexture, type TextureEncoding, check, count, finite, finites, flag, list, member, numbers, object, openAssetContainer,
  optional, within,
} from './assetContainer';

import type { BakedLocalLight } from '../domain/scene3d/mapLocalLights';
import type { MapAmbientBundle } from '../domain/scene3d/mapAmbientEffects';
import type { SkyEffectLayer, SkyEffectsBundle } from '../domain/scene3d/skyEffects';

/* No Three imports: this module is loaded with the page, the renderer is not. */

export type MapTextureEncoding = TextureEncoding;
export type MapAlphaMode = 'opaque' | 'cutout' | 'blend' | 'additive' | 'multiply' | 'mod2x';
type Pair = readonly [number, number];
type Triple = readonly [number, number, number];
type Quad = readonly [number, number, number, number];
/** `[a, b, tx, c, d, ty]`: `u' = a*u + b*v + tx`, `v' = c*u + d*v + ty`. */
export type MapAffine = readonly [number, number, number, number, number, number];
/** Twelve numbers, three rows of four: `out.r = m0*r + m1*g + m2*b + m3`, and so on. */
export type MapColorMatrix = readonly number[];
/** 0 biplanar, 1 the first coordinate set, 2 the second. */
export type MapUvSet = 0 | 1 | 2;

export type MapTexture = AssetTexture;

export interface MapLayer {
  readonly distanceSoftness?: number;
  readonly borderRoughness?: MapBorderRoughness | null;
  readonly borderColor?: MapBorderColor;
  readonly texture: number;
  readonly height: number;
  readonly uvSet: MapUvSet;
  readonly uv: MapAffine;
  /** Colour correction where the tint mask is zero; null is none. */
  readonly correct: MapColorMatrix | null;
  readonly tinted: MapColorMatrix;
  /** Contrast and brightness of the height texture's tint mask. */
  readonly tintMask: Pair;
  readonly modelTint: boolean;
  readonly vertexColorMode: 0 | 1 | 2;
  readonly occlusion?: { readonly levels: Triple; readonly combine: number; readonly replace: number };
  readonly surface?: {
    readonly composition: Quad;
    readonly bevel?: {
      readonly spread: number;
      readonly softness: number;
      readonly offset: number;
      readonly strength: number;
      readonly curve: number;
      readonly layerAmount: Pair;
    };
  };
  readonly heightScale: number;
  readonly heightZero: number;
  readonly softness: number;
  readonly maskWithHeight: number;
  readonly underlying: number;
  readonly colorOverlay: number;
  readonly colorReplace: number;
  readonly facing: { readonly direction: Triple; readonly spread: number; readonly softness: number } | null;
}

export interface MapColorOverlay {
  readonly texture: number;
  readonly uvSet: MapUvSet;
  readonly uv: MapAffine;
  readonly layerStrength: Triple;
  readonly maskStrength: Triple;
  readonly darkness: number;
  readonly brightness: number;
}

export interface MapBlendMask {
  readonly texture: number;
  readonly channel: 'r' | 'g' | 'a';
  readonly uv: MapAffine;
  readonly softness:
    | { readonly source: 'constant'; readonly value: number }
    | { readonly source: 'maskRed' }
    | { readonly source: 'paintAlpha' };
  readonly border: { readonly offset: number; readonly softness: number; readonly strength: number; readonly tint: Triple } | null;
}

/** Layers over the material's own colour, which is layer 1. Colours are linear. */
export type MapBlend =
  | {
    readonly kind: 'height';
    readonly newBlending: boolean;
    readonly colorTint: Triple;
    readonly modelTintAmount: number;
    /** Two or three, layer 1 first. */
    readonly layers: readonly MapLayer[];
    readonly overlay: MapColorOverlay | null;
  }
  | {
    readonly kind: 'mask';
    readonly layer2: number;
    readonly layer1Uv: MapAffine;
    readonly layer2Uv: MapAffine;
    readonly tint1: Triple;
    readonly tint2: Triple;
    /** Null when the paint alone is the weight. */
    readonly mask: MapBlendMask | null;
  }
  /** A texture on the second coordinate set, multiplied or laid over. */
  | { readonly kind: 'decal'; readonly texture: number; readonly multiply: boolean };

function readWaterShader(value: unknown, texture: (value: unknown) => number) {
  const source = object(value);
  if (source['kind'] === 'flow') {
    const params = finites(source, 'worldPositionScale', 'worldUvScale', 'normalUvScale', 'noiseUvScale',
      'timeScale', 'phaseInterval', 'scrollDistance', 'lerpExponent', 'noiseStrength', 'bumpStrength',
      'refractionAmount', 'clipAdjustment', 'depthStart', 'depthEnd', 'reflectionPower');
    check(params.phaseInterval > 0 && params.depthEnd > params.depthStart);
    return {
      kind: 'flow' as const, ...params,
      flowMap: texture(source['flowMap']), noiseMap: texture(source['noiseMap']),
      refractionTint: triple(source['refractionTint']), reflectionDirection: triple(source['reflectionDirection']),
      reflectionColor: triple(source['reflectionColor']),
    };
  }
  check(source['kind'] === 'fancy');
  return {
    kind: 'fancy' as const,
    ...finites(source, 'wavesHeightOffset', 'wavesNormalJitter', 'reflectionDistanceEffect', 'edgeShapeEffect',
      'edgeHardness', 'debrisWobble', 'debrisOilyness', 'cubeIntensity', 'environmentBrightness',
      'specularNormalMultiple', 'specularBloomThreshold', 'specularBloomStrength'),
    cubeRoughness: pair(source['cubeRoughness']),
    triplanarCaustics: flag(source['triplanarCaustics']),
    ssr: optional(source['ssr'], (value) => {
      const ssr = object(value);
      return { steps: within(ssr['steps'], 0, 0xffff), ...finites(ssr, 'stepSize', 'jitter', 'thickness',
        'brightness', 'boostThreshold', 'boost') };
    }),
  };
}

export interface MapWater {
  readonly shader: ReturnType<typeof readWaterShader>;
  readonly waves: number;
  readonly debris: number | null;
  readonly depth: number;
  readonly planeOffset: number;
  readonly glossiness: number;
  readonly maxDepth: number;
  readonly fogColor: Triple;
  readonly fogStrength: number;
  readonly decayColor: Triple;
  readonly decayStrength: number;
  readonly fogShadowStrength: number;
  readonly darkening: number;
  readonly waveScale: Pair;
  readonly direction: number;
  readonly speed: number;
  /** 1 to 4. */
  readonly iterations: number;
  readonly frequencyWeights: Triple;
  readonly phaseOffset: number;
  readonly sharpness: number;
  readonly normalStrength: number;
  readonly roughness: Pair;
  readonly debrisRange: Pair;
  readonly debrisScale: number;
  readonly debrisSharpness: number;
  readonly debrisReflectance: number;
  readonly debrisTint: Triple;
  readonly reflectance: number;
  readonly fresnelExponent: number;
  readonly specularPower: number;
  readonly skyboxFade?: { readonly min: Pair; readonly max: Pair; readonly range: number };
}

export interface MapAnimation {
  /** Columns and rows. */
  readonly grid: Pair;
  readonly frames: number;
  readonly frameSeconds: number;
  readonly offsetSeconds: number;
}

/** Linear material data, sampled in the layer's own coordinate system. */
export interface MapSurfaceLayer {
  /** Encoded tangent normal in RG and roughness in B. */
  readonly normalRoughness: number | null;
  readonly normalUv: MapAffine;
  readonly normalUvSet: MapUvSet;
  readonly occlusion: number | null;
  readonly occlusionChannel: 'r' | 'b' | 'a';
  readonly occlusionUv: MapAffine;
  readonly occlusionUvSet: MapUvSet;
}

export interface MapParallaxLayer {
  readonly color: number;
  readonly offset: number;
  readonly refraction: number;
  readonly blur: Pair;
  readonly emissive: Triple;
}

const DETAIL_MODES = ['mod2x', 'overlay', 'normal', 'overlayNormal', 'environment', 'lightmapped'] as const;

export interface MapDetail {
  readonly layer: number;
  readonly color: number | null;
  readonly normal: number | null;
  readonly mask: number | null;
  readonly mode: typeof DETAIL_MODES[number];
  readonly uv: MapAffine;
  readonly uvSet: MapUvSet;
  readonly maskUvSet: 1 | 2;
  readonly strength: number;
  readonly blendFactor: number;
  readonly blendToFull: number;
  readonly gamma22: boolean;
  readonly tint: Triple;
}

export interface MapFoliageVolume {
  readonly dimensions: Triple;
  readonly data: Uint8Array;
}

interface FoliageNoise {
  readonly scale: Triple;
  readonly speed: Triple;
  readonly strength: number;
  readonly falloff: number;
}

export interface MapMaterialEffects {
  readonly selfIllum?: {
    readonly maskTexture: number | null;
    readonly tint: Triple;
    readonly brightness: number;
    readonly scale: number;
    readonly albedoFactor: number;
    readonly scrollSpeed: Pair;
    readonly useSecondaryUv: boolean;
  } | null;
  readonly foliage?: {
    readonly surface?: {
      readonly normalRoughness: Triple;
      readonly vertexLighting?: Quad;
    } | null;
    readonly noiseMap: number | null;
    readonly wind: { readonly mode: 'sway'; readonly sway: Quad; readonly flutter: Quad }
      | { readonly mode: 'noise'; readonly layers: readonly [FoliageNoise, FoliageNoise]; readonly useEnvWind: boolean }
      | null;
  } | null;
  readonly transmissive?: {
    readonly texture: number | null;
    readonly useAlbedo: boolean;
    readonly disableShadows?: boolean;
  } | null;
  readonly waterFoamCaustics?: {
    readonly foamTexture: number | null;
    readonly debrisNormalTexture: number | null;
    readonly causticsEnabled: boolean;
    readonly causticsStrength: number;
    readonly foamScale: number;
    readonly foamDepth: number;
    readonly foamRange: Pair;
    readonly foamWobble: number;
    readonly foamColor: Triple;
    readonly debrisNormalStrength: number;
    readonly causticUvScale: number;
    readonly causticDistortion: number;
    readonly causticSharpness: number;
    readonly causticDepthFalloff: number;
    readonly causticShadowCutoff: number;
    readonly causticsTint: Triple;
  } | null;
}

export interface MapWetness {
  readonly waves: number;
  readonly height: {
    readonly texture: number; readonly uv: MapAffine; readonly uvSet: 0 | 1; readonly scale: number; readonly zero: number;
  } | null;
  readonly darkening: Triple;
  readonly sedimentTint: Triple;
  readonly sedimentOpacity: number;
  readonly sedimentHeight: number;
  readonly puddleHeight: number;
  readonly puddleStrength: number;
  readonly puddleSoftness: number;
  readonly puddleRoughness: number;
  readonly edgeStrength: number;
  readonly edgeSpread: number;
  readonly edgeSoftness: number;
  readonly sheenStrength: number;
  readonly horizontalTolerance: number;
  readonly underlyingHeightInfluence: number;
  readonly rainStrength: number;
  readonly rippleStrength: number;
  readonly verticalPuddles: boolean;
  readonly adjustHeight: boolean;
}

export interface MapWetWeather {
  readonly coverage: number;
  readonly drying: number;
  readonly rain: number;
  readonly ripples: number;
  readonly direction: number;
}

interface MapBorderShape {
  readonly spread: number;
  readonly softness: number;
  readonly offset: number;
  readonly layerAmount: Pair;
  readonly tintMask: boolean;
}

export interface MapBorderRoughness extends MapBorderShape {
  readonly roughness: number;
}

interface MapBorderColor extends MapBorderShape {
  readonly mode: 0 | 1 | 2 | 3;
  readonly tint: Triple;
}

export interface MapMaterialResponse {
  readonly effects?: MapMaterialEffects;
  readonly metalness: number;
  readonly reflectance: number | null;
  readonly metalnessTexture: boolean;
  readonly detail: readonly MapDetail[];
  readonly waterRefractionLimit: number | null;
  readonly glass: { readonly tint: number | null; readonly opacityRange: Pair; readonly roughness: number } | null;
  readonly parallax: {
    readonly mask: number;
    readonly layers: readonly [MapParallaxLayer, MapParallaxLayer];
    readonly emissiveFresnel: number;
  } | null;
}

export interface MapMaterial {
  readonly wetness?: MapWetness | null;
  /** sRGB base colour; null is white, so the colour comes from the tints. */
  readonly texture: number | null;
  readonly tintMask: number | null;
  readonly alpha: MapAlphaMode;
  readonly alphaCutoff: number;
  readonly alphaCutoffs?: readonly number[];
  readonly opacity: number;
  readonly twoSided: boolean;
  readonly dontFlipBackfaceNormals?: boolean;
  readonly noShadowCast?: boolean;
  readonly alphaEdgeStrength?: number;
  readonly twoTexture?: { readonly texture: number; readonly primaryUv: MapAffine; readonly secondaryUv: MapAffine; readonly offsetRate: Pair | null };
  readonly uvScale: Pair;
  readonly uvOffset: Pair;
  /** No lighting applies, and its batches carry no light. */
  readonly unlit: boolean;
  /** Coordinate units per second; zero is still. */
  readonly scroll: Pair;
  readonly animation: MapAnimation | null;
  readonly blend: MapBlend | null;
  readonly water: MapWater | null;
  /** In blend order, including empty layers. Empty when no layer has surface data. */
  readonly surfaceLayers: readonly MapSurfaceLayer[];
  readonly response?: MapMaterialResponse;
}

export interface MapBatch {
  readonly distanceFade?: { readonly origin: Triple; readonly start: number; readonly end: number };
  readonly material: number;
  readonly overlay: boolean;
  readonly order: number;
  readonly uvOrigin: Pair;
  readonly uvStep: Pair;
  /** Grid units: Source position = origin + q * step. */
  readonly positions: Uint16Array;
  /** Signed octahedral coordinates biased by 127. Both bytes are 255 when missing. */
  readonly normals?: Uint8Array | null;
  readonly uvs: Uint16Array;
  /** The second coordinate set; null reads as zero. */
  readonly uvs2: { readonly origin: Pair; readonly step: Pair; readonly data: Uint16Array } | null;
  /** sRGB tint and linear alpha per vertex; null means untinted. */
  readonly tints: Uint8Array | null;
  /** Linear weights whose meaning the material kind gives; null is (0, 0, 0, 255). */
  readonly paint: Uint8Array | null;
  /** Painted vertex colour; null is white. */
  readonly colors: Uint8Array | null;
  /** Unsigned normalised lightmap coordinates; only a lit batch has them, and only in a lightmapped scene. */
  readonly lightmapUvs: Uint16Array | null;
  /**
   * The light probes' irradiance as (rgb / 255)^2 * 4 and the visible share of the sun; every lit batch has it.
   * Beside lightmap coordinates its irradiance lights what the baker left unlit in the lightmap, and the share of
   * the sun is unused; it is zero where the world has no probe volume.
   */
  readonly light: Uint8Array | null;
  /** Eighths of a Source unit from the water surface to its bed. */
  readonly indices: Uint16Array;
  /** Contiguous draw ranges with conservative bounds in the map's position grid. */
  readonly sections: readonly MapBatchSection[];
  /** Triples of exclusive index end, membership offset, and membership length. */
  readonly visibilityRuns?: Uint32Array;
}

export interface MapVisibility {
  readonly min: Triple;
  readonly max: Triple;
  readonly gridSize: number;
  readonly clusterCount: number;
  readonly rowBytes: number;
  readonly skyCluster: number;
  readonly sunCluster: number;
  readonly nodes: Uint32Array;
  readonly regions: Uint32Array;
  readonly masks: Uint32Array;
  readonly rows: Uint8Array;
  readonly memberships: Uint16Array;
}

export interface MapBatchSection {
  readonly indexCount: number;
  readonly min: Triple;
  readonly max: Triple;
}

export interface MapTonemap {
  readonly scale: number;
  readonly shoulder: number;
  readonly linearStrength: number;
  readonly linearAngle: number;
  readonly toeStrength: number;
  readonly toeNum: number;
  readonly toeDen: number;
  readonly white: number;
}

type Five<T> = readonly [T, T, T, T, T];

/** Master post-processing volume. Each weight and linear RGB tint controls one bloom scale. */
export interface MapBloom {
  readonly addStrength: number;
  readonly screenStrength: number;
  readonly blurStrength: number;
  readonly threshold: number;
  readonly thresholdWidth: number;
  readonly skyboxStrength?: number | null;
  readonly startValue?: number | null;
  readonly blendMode?: 'add' | 'screen' | 'blur' | null;
  readonly weights: Five<number>;
  readonly tints: Five<Triple>;
}

/** Compiled RGBA8888 LUT, with red varying along X, green along Y and blue along Z. */
export interface MapColorCorrection {
  readonly size: number;
  readonly data: Uint8Array;
}

export interface MapExposureMetering {
  readonly minShadowLum: number;
  readonly maxShadowLum: number;
  readonly minHighlightLum: number;
  readonly maxHighlightLum: number;
  readonly exposureBiasShadows: number;
  readonly exposureBiasHighlights: number;
}

export interface MapExposure {
  readonly metering?: MapExposureMetering | null;
  readonly enabled: boolean;
  readonly min: number;
  readonly max: number;
  readonly speedUp: number;
  readonly speedDown: number;
  readonly biasScale: number;
  /** Linear factor on the clamped automatic exposure target. */
  readonly compensation: number;
}

export interface MapReflectionProbe {
  readonly normalization?: Quad;
  readonly slice: number;
  readonly origin: Triple;
  readonly rows: readonly [Triple, Triple, Triple];
  readonly mins: Triple;
  readonly maxs: Triple;
  readonly projectionMins: Triple;
  readonly projectionMaxs: Triple;
  readonly edgeFade: Triple;
  readonly priority: number;
}

export interface MapLocalIbl {
  readonly slices: number;
  readonly columns: number;
  readonly mips: readonly { readonly edge: number; readonly data: Uint32Array }[];
  readonly probes: readonly MapReflectionProbe[];
}

export interface MapFogLayer {
  readonly enabled: boolean;
  readonly start: number;
  readonly end: number;
  readonly maxOpacity: number;
  readonly color: Triple;
  /** Source height at full density, zero density and the falloff exponent. */
  readonly height: Triple | null;
  readonly exponent: number;
  readonly lod: number;
}

export interface MapAtmosphere {
  readonly gradient: MapFogLayer | null;
  readonly cubemap: MapFogLayer | null;
}

export interface MapLighting {
  readonly sunShadow?: { readonly castShadows: boolean; readonly angularDiameter: number };
  readonly wetWeather?: MapWetWeather | null;
  /** Source space, unit length, toward the sun. */
  readonly sunDirection: Triple;
  /** Linear; zero is no sun. */
  readonly sunColor: Triple;
  readonly tonemap: MapTonemap;
  readonly exposure: MapExposure;
  readonly bloom: MapBloom | null;
  readonly colorCorrection: MapColorCorrection | null;
  readonly localIbl?: MapLocalIbl | null;
  readonly fog?: MapAtmosphere;
  /** Null when no batch is lightmapped: every lit batch is lit by its probe light alone. */
  readonly lightmap: {
    readonly irradiance: number;
    readonly directional?: number | null;
    readonly shadow: number;
    readonly shadowMask: Quad;
    readonly uvScale: Pair;
  } | null;
}

/** The 3D skybox, drawn behind the map with a scaled camera. */
export interface MapSky {
  readonly fog?: MapAtmosphere;
  readonly fogBackdrop?: MapBackdrop;
  /** Where the map places it, in map space. */
  readonly reference: Triple;
  readonly camera: { readonly origin: Triple; readonly scale: number };
  readonly sunDirection: Triple;
  readonly sunColor: Triple;
  /** The grid of these batches, in sky space. */
  readonly origin: Triple;
  readonly step: Triple;
  readonly batches: readonly MapBatch[];
  readonly effects?: SkyEffectsBundle;
  readonly effectTextures?: ReadonlyMap<string, number>;
  readonly ambient?: MapAmbientBundle;
}

/** The 2D sky cube: unsigned BC6H. */
export interface MapBackdrop {
  /** Face edge of the first level. */
  readonly size: number;
  /** Level i has the edge size >> i and holds +X -X +Y -Y +Z -Z. */
  readonly mips: readonly Uint8Array[];
  readonly intensity: Triple;
  /** Material rotation in turns, horizon offset, render-only gain. */
  readonly shader?: Triple;
  /** Degrees. */
  readonly yaw: number;
}

/** RGB irradiance in the map's linear units (as squared bytes times 4) and direct-sun visibility. */
export interface MapActorLighting {
  readonly origin: Triple;
  readonly step: number;
  readonly dimensions: Triple;
  readonly data: Uint8Array;
}

/** An oriented Source light-probe box, ordered by selection priority. */
export interface MapLightProbe {
  readonly origin: Triple;
  readonly rows: readonly [Triple, Triple, Triple];
  readonly scales: Triple;
  readonly mins: Triple;
  readonly maxs: Triple;
  readonly dimensions: Triple;
  readonly irradiance: Uint32Array;
  readonly sunDimensions: Triple;
  readonly sun: Uint8Array;
}

export interface MapDynamicProp {
  /** Ordinal in the world entity lumps. */
  readonly entityIndex: number;
  readonly hammerUniqueId: string | null;
  readonly kind: 'breakable' | 'rotatingDoor';
  readonly classname: string;
  readonly name: string | null;
  readonly model: string | null;
  readonly pivotOrigin: Triple;
  /** Source pitch, yaw and roll in degrees. Apply Rz(yaw) Ry(pitch) Rx(roll). */
  readonly initialAngles: Triple;
  readonly initiallyVisible: boolean;
  readonly health: number | null;
  readonly spawnflags: number | null;
  readonly distance: number | null;
  /** Quantized geometry in Source coordinates relative to the prop's pivot. */
  readonly origin: Triple;
  readonly step: Triple;
  /** Includes per-vertex lighting sampled in the world-space spawn pose. */
  readonly batches: readonly MapBatch[];
}

/** Source coordinates (Z up). Batches are listed in draw order. */
export interface MapScene {
  readonly origin: Triple;
  readonly step: Triple;
  readonly textures: readonly MapTexture[];
  readonly materials: readonly MapMaterial[];
  readonly batches: readonly MapBatch[];
  readonly dynamicProps?: readonly MapDynamicProp[];
  readonly visibility?: MapVisibility;
  readonly lighting: MapLighting;
  readonly actorLighting: MapActorLighting | null;
  readonly hasLightProbes: boolean;
  readonly sky: MapSky | null;
  readonly backdrop: MapBackdrop | null;
  readonly fogBackdrop?: MapBackdrop;
  readonly environmentBrdf?: Uint16Array | null;
  readonly bakedLocalLights?: readonly BakedLocalLight[];
  readonly ambient?: MapAmbientBundle;
  readonly foliageVolumes?: readonly MapFoliageVolume[];
}

export interface DecodedMapScene extends MapScene {
  readonly dynamicProps: readonly MapDynamicProp[];
}

const VERSION = 13;
const MAX_BACKDROP_EDGE = 512;
const REFLECTION_EDGE = 64;
const REFLECTION_MIPS = 4;
const ENCODINGS: readonly MapTextureEncoding[] = ['bc1', 'bc3', 'bc7', 'rgba8', 'r8', 'bc4', 'bc5', 'bc6h'];
const ALPHA_MODES: readonly MapAlphaMode[] = ['opaque', 'cutout', 'blend', 'additive', 'multiply', 'mod2x'];

/** Whether a texture of an encoding fits a slot. */
type Slot = (encoding: MapTextureEncoding) => boolean;
const colour: Slot = (encoding) => encoding === 'bc1' || encoding === 'bc3' || encoding === 'bc7' || encoding === 'rgba8';
const mask: Slot = (encoding) => encoding === 'r8';
const colourOrMask: Slot = (encoding) => colour(encoding) || mask(encoding);

const text = (value: unknown): string => {
  check(typeof value === 'string');
  return value;
};
const tuple = <T>(value: unknown, read: (value: unknown) => T): [T, T] => {
  const entries = list(value);
  check(entries.length === 2);
  return [read(entries[0]), read(entries[1])];
};
const pair = (value: unknown) => numbers(value, 2) as unknown as Pair;
const triple = (value: unknown) => numbers(value, 3) as unknown as Triple;
const quad = (value: unknown) => numbers(value, 4) as unknown as Quad;
const affine = (value: unknown) => numbers(value, 6) as unknown as MapAffine;
const colorMatrix = (value: unknown): MapColorMatrix => numbers(value, 12);

function grid(value: unknown): { readonly origin: Triple; readonly step: Triple } {
  const source = object(value);
  const step = triple(source['step']);
  check(step.every((size) => size > 0));
  return { origin: triple(source['origin']), step };
}

function fogLayer(value: unknown): MapFogLayer {
  const source = object(value);
  const scalars = finites(source, 'start', 'end', 'maxOpacity', 'exponent', 'lod');
  const color = triple(source['color']);
  const height = optional(source['height'], triple);
  check(scalars.start >= 0 && scalars.end >= scalars.start && scalars.maxOpacity >= 0 && scalars.maxOpacity <= 1
    && scalars.exponent > 0 && color.every((v) => v >= 0)
    && (height === null || height[0] !== height[1] && height[2] > 0));
  return { ...scalars, color, height, enabled: flag(source['enabled']) };
}

function localIbl(value: unknown, uint32s: (offset: unknown, length: number) => Uint32Array): MapLocalIbl {
  const source = object(value);
  const slices = within(source['slices'], 1, 256);
  const columns = Math.ceil(Math.sqrt(slices));
  const offsets = list(source['mips']);
  const entries = list(source['probes']);
  check(offsets.length === REFLECTION_MIPS && entries.length >= 1 && entries.length <= 1024);
  let previousPriority = Infinity;
  const probes = entries.map((entry): MapReflectionProbe => {
    const probe = object(entry);
    const rows = list(probe['rows']);
    const mins = triple(probe['mins']), maxs = triple(probe['maxs']);
    const projectionMins = triple(probe['projectionMins']), projectionMaxs = triple(probe['projectionMaxs']);
    const edgeFade = triple(probe['edgeFade']);
    const priority = finite(probe['priority']);
    check(rows.length === 3 && Number.isInteger(priority) && priority <= previousPriority
      && mins.every((min, i) => min < maxs[i]! && projectionMins[i]! < projectionMaxs[i]! && edgeFade[i]! >= 0));
    previousPriority = priority;
    return { slice: within(probe['slice'], 0, slices - 1), origin: triple(probe['origin']),
      rows: [triple(rows[0]), triple(rows[1]), triple(rows[2])], mins, maxs, projectionMins, projectionMaxs, edgeFade, priority,
      ...(probe['normalization'] === undefined ? {} : { normalization: quad(probe['normalization']) }) };
  });
  const mips = offsets.map((offset, level) => {
    const edge = (REFLECTION_EDGE >> level) * columns;
    return { edge, data: uint32s(offset, edge * edge) };
  });
  return { slices, columns, mips, probes };
}

function readBakedLocalLight(value: unknown): BakedLocalLight {
  const light = object(value);
  const bounds = optional(light['illumination'], (entry) => {
    const rows = list(entry);
    check(rows.length === 3);
    return [quad(rows[0]), quad(rows[1]), quad(rows[2])] as const;
  });
  const shape = object(light['shapeSize']);
  const distanceFade = light['distanceFade'] === undefined ? undefined : pair(light['distanceFade']);
  if (distanceFade !== undefined) {
    check(distanceFade[0] >= 0 && distanceFade[0] <= distanceFade[1] && distanceFade[1] > 0);
  }
  const priority = light['priority'] === undefined ? undefined : finite(light['priority']);
  if (priority !== undefined) {
    check(Number.isInteger(priority) && priority >= -0x80000000 && priority <= 0x7fffffff);
  }
  return {
    kind: member(['Barn', 'Omni', 'Rect', 'Spot'] as const, light['kind']),
    position: triple(light['position']), direction: triple(light['direction']), right: triple(light['right']),
    up: triple(light['up']), color: triple(light['color']), falloff: triple(light['falloff']),
    lumens: optional(light['lumens'], finite), illumination: bounds, cookie: optional(light['cookie'], text),
    ...finites(light, 'range', 'minRoughness'),
    shapeSize: { ...finites(shape, 'width', 'height', 'inverseNear', 'softX', 'softY', 'skirt', 'skirtNear',
      'roundness', 'innerAngle', 'outerAngle', 'angleSegmentHalfLength'), shear: pair(shape['shear']) },
    bakedShadowIndex: optional(light['bakedShadowIndex'], (entry) => within(entry, 1, 3) as 1 | 2 | 3),
    ...(distanceFade === undefined ? {} : { distanceFade }),
    ...(priority === undefined ? {} : { priority }),
    renderDiffuse: flag(light['renderDiffuse']), renderSpecular: flag(light['renderSpecular']),
  };
}

function readAmbient(value: unknown): MapAmbientBundle {
  const ambient = object(value);
  return {
    emitters: list(ambient['emitters']).map((entry) => {
      const emitter = object(entry);
      return {
        position: triple(emitter['position']), angles: triple(emitter['angles']), scale: triple(emitter['scale']),
        tint: triple(emitter['tint']), velocity: optional(emitter['velocity'], triple),
        bounds: optional(emitter['bounds'], (entry) => tuple(entry, triple)),
        effect_name: text(emitter['effect_name']), start_active: flag(emitter['start_active']),
        texture: optional(emitter['texture'], text), snapshot: optional(emitter['snapshot'], text),
        kind: member(['rain', 'waterfall', 'steam', 'dust_motes', 'dust_fog', 'paper_devil', 'other'] as const, emitter['kind']),
      };
    }),
    ropes: list(ambient['ropes']).map((entry) => {
      const rope = object(entry);
      return {
        ...finites(rope, 'slack', 'width'), start: triple(rope['start']), end: triple(rope['end']),
        radius_scales: tuple(rope['radius_scales'], pair), color: triple(rope['color']),
        node_colors: tuple(rope['node_colors'], triple), material: optional(rope['material'], text),
        subdivisions: within(rope['subdivisions'], 1, 255),
      };
    }),
    wind: optional(ambient['wind'], (entry) => {
      const wind = object(entry);
      return { direction: triple(wind['direction']), ...finites(wind, 'min_speed', 'max_speed', 'gust_duration'),
        gust_interval: pair(wind['gust_interval']), gust_speed: pair(wind['gust_speed']) };
    }),
  };
}

function readSkyLayer(value: unknown): SkyEffectLayer {
  const layer = object(value);
  const positions = list(layer['positions']).map(triple);
  const normals = list(layer['normals']).map(triple);
  const uvs = list(layer['uvs']).map(pair);
  const tints = list(layer['tints']).map((entry) => quad(entry).map((channel) => within(channel, 0, 255)) as unknown as Quad);
  check(positions.length === normals.length && positions.length === uvs.length && positions.length === tints.length);
  const triangles = list(layer['triangles']).map((entry) =>
    triple(entry).map((index) => within(index, 0, positions.length - 1)) as unknown as Triple);
  const p = object(layer['params']);
  const masks = list(p['masks']).map((entry) => {
    const mask = object(entry);
    return { texture: optional(mask['texture'], text), panSpeed: pair(mask['panSpeed']), scale: pair(mask['scale']) };
  });
  check(masks.length === 3);
  const fade = (entry: unknown) => finites(object(entry), 'min', 'max', 'falloff');
  return {
    material: text(layer['material']), positions, normals, uvs, tints, triangles, renderOrder: finite(layer['renderOrder']),
    params: {
      ...finites(p, 'colorBoost', 'opacityScale', 'fresnelExponent', 'fadeDistance'),
      colorTexture: text(p['colorTexture']), masks: [masks[0]!, masks[1]!, masks[2]!],
      tintMask: optional(p['tintMask'], text), address: tuple(p['address'], (entry) => member(['repeat', 'mirror', 'clamp'] as const, entry)),
      colorTint: triple(p['colorTint']), colorScroll: pair(p['colorScroll']),
      fresnel: fade(p['fresnel']), fade: fade(p['fade']),
      fogEnabled: flag(p['fogEnabled']), blend: member(['translucent', 'additive'] as const, p['blend']),
      twoSided: flag(p['twoSided']), flipBackfaceNormals: flag(p['flipBackfaceNormals']), depthTest: flag(p['depthTest']),
      depthFeather: optional(p['depthFeather'], (entry) => finites(object(entry), 'distance', 'falloff')),
    },
  };
}

function decode(buffer: ArrayBuffer): DecodedMapScene {
  check(buffer.byteLength <= 384 * 1024 * 1024);
  // oxlint-disable-next-line typescript/unbound-method -- openAssetContainer returns arrow-function closures over the buffer that never read `this`
  const { manifest, bytes, uint16s: shorts, uint32s, texture } = openAssetContainer(buffer, 'VMSC', VERSION);
  const textures = list(manifest['textures']).map((value): MapTexture => texture(value, ENCODINGS));

  /* The lightmap textures clamp where every material texture repeats, so no material may share them. */
  const lightmaps = new Set<number>();
  const lightmapTexture = (value: unknown, accepts: Slot): number => {
    const index = count(value);
    check(index < textures.length && accepts(textures[index]!.encoding) && textures[index]!.mips.length === 1);
    lightmaps.add(index);
    return index;
  };
  const lighting = ((value: unknown): MapLighting => {
    const source = object(value);
    const tonemap = finites(object(source['tonemap']),
      'scale', 'shoulder', 'linearStrength', 'linearAngle', 'toeStrength', 'toeNum', 'toeDen', 'white');
    const exposure = object(source['exposure']);
    const enabled = exposure['enabled'];
    const range = finites(exposure, 'min', 'max', 'speedUp', 'speedDown', 'biasScale', 'compensation');
    check(typeof enabled === 'boolean' && range.min > 0 && range.max >= range.min
      && range.speedUp >= 0 && range.speedDown >= 0 && range.biasScale > 0 && range.compensation > 0);
    const fog = object(source['fog']);
    return {
      sunDirection: triple(source['sunDirection']),
      sunColor: triple(source['sunColor']),
      ...(source['sunShadow'] === undefined ? {} : { sunShadow: (() => {
        const shadow = object(source['sunShadow']);
        const { angularDiameter } = finites(shadow, 'angularDiameter');
        check(angularDiameter >= 0 && angularDiameter <= 179);
        return { castShadows: flag(shadow['castShadows']), angularDiameter };
      })() }),
      tonemap,
      exposure: { enabled, ...range, metering: optional(exposure['metering'], (entry) => {
        const metering = finites(object(entry), 'minShadowLum', 'maxShadowLum', 'minHighlightLum', 'maxHighlightLum',
          'exposureBiasShadows', 'exposureBiasHighlights');
        check(metering.minShadowLum >= 0 && metering.maxShadowLum >= metering.minShadowLum
          && metering.minHighlightLum >= 0 && metering.maxHighlightLum >= metering.minHighlightLum);
        return metering;
      }) },
      fog: { gradient: optional(fog['gradient'], fogLayer), cubemap: optional(fog['cubemap'], fogLayer) },
      localIbl: optional(source['localIbl'], (entry) => localIbl(entry, uint32s)),
      ...(source['wetWeather'] === undefined ? {} : {
        wetWeather: optional(source['wetWeather'], (entry) =>
          finites(object(entry), 'coverage', 'drying', 'rain', 'ripples', 'direction')),
      }),
      colorCorrection: optional(source['colorCorrection'], (value) => {
        const lut = object(value);
        const size = count(lut['size']);
        check(size > 0 && Number.isSafeInteger(4 * size ** 3));
        return { size, data: bytes(lut['data'], 4 * size ** 3) };
      }),
      bloom: optional(source['bloom'], (value) => {
        const bloom = object(value);
        const params = finites(bloom, 'addStrength', 'screenStrength', 'blurStrength', 'threshold', 'thresholdWidth');
        const tints = list(bloom['tints']);
        check(tints.length === 5);
        return { ...params, weights: numbers(bloom['weights'], 5) as unknown as Five<number>,
          ...(bloom['skyboxStrength'] === undefined ? {} : { skyboxStrength: finite(bloom['skyboxStrength']) }),
          ...(bloom['startValue'] === undefined ? {} : { startValue: finite(bloom['startValue']) }),
          ...(bloom['blendMode'] === undefined ? {} : {
            blendMode: (['add', 'screen', 'blur'] as const)[within(bloom['blendMode'], 0, 2)]!,
          }),
          tints: [triple(tints[0]), triple(tints[1]), triple(tints[2]), triple(tints[3]), triple(tints[4])] as const };
      }),
      lightmap: optional(source['lightmap'], (entry) => {
        const lightmap = object(entry);
        const irradiance = lightmapTexture(lightmap['irradiance'], (encoding) => encoding === 'bc6h');
        const directional = optional(lightmap['directional'], (index) => lightmapTexture(index, (encoding) => encoding === 'bc1'));
        if (directional !== null) {
          const base = textures[irradiance]!.mips[0]!, atlas = textures[directional]!.mips[0]!;
          check(base.width === atlas.width && base.height === atlas.height);
        }
        return {
          irradiance, directional,
          shadow: lightmapTexture(lightmap['shadow'], (encoding) => encoding === 'bc4' || encoding === 'bc5' || encoding === 'bc7'),
          shadowMask: quad(lightmap['shadowMask']),
          uvScale: pair(lightmap['uvScale']),
        };
      }),
    };
  })(manifest['lighting']);
  const actorLighting = optional(manifest['actor_lighting'], (value): MapActorLighting => {
    const source = object(value);
    const dimensions = numbers(source['dimensions'], 3).map((size) => within(size, 1, 128)) as unknown as Triple;
    const cells = dimensions[0] * dimensions[1] * dimensions[2];
    check(cells <= 262_144);
    const step = finite(source['step']);
    check(step > 0);
    return { origin: triple(source['origin']), step, dimensions, data: bytes(source['data'], cells * 4) };
  });

  const hasLightProbes = flag(manifest['has_light_probes']);

  const reference = (value: unknown, accepts: Slot): number => {
    const index = count(value);
    check(index < textures.length && !lightmaps.has(index) && accepts(textures[index]!.encoding));
    return index;
  };
  const uvSet = (value: unknown) => within(value, 0, 2) as MapUvSet;

  const surfaceLayer = (value: unknown): MapSurfaceLayer => {
    const source = object(value);
    const occlusionChannel = member(['r', 'b', 'a'] as const, source['occlusionChannel']);
    return {
      normalRoughness: optional(source['normalRoughness'], (index) => reference(index, colour)),
      normalUv: affine(source['normalUv']),
      normalUvSet: uvSet(source['normalUvSet']),
      occlusion: optional(source['occlusion'], (index) => reference(index, occlusionChannel === 'r' ? colourOrMask : colour)),
      occlusionChannel,
      occlusionUv: affine(source['occlusionUv']),
      occlusionUvSet: uvSet(source['occlusionUvSet']),
    };
  };

  const layer = (value: unknown): MapLayer => {
    const source = object(value);
    const occlusion = optional(source['occlusion'] ?? null, (entry) => object(entry));
    const surface = optional(occlusion?.['surface'] ?? null, (entry) => {
      const data = object(entry);
      const bevel = optional(data['bevel'] ?? null, (entry) => {
        const data = object(entry);
        return { ...finites(data, 'spread', 'softness', 'offset', 'strength', 'curve'), layerAmount: pair(data['layerAmount']) };
      });
      return { composition: quad(data['composition']), ...(bevel === null ? {} : { bevel }) };
    });
    const border = optional(source['borderRoughness'] ?? null, (entry) => {
      const data = object(entry);
      const shape = { ...finites(data, 'spread', 'softness', 'offset'),
        layerAmount: pair(data['layerAmount']), tintMask: flag(data['tintMask']) };
      const color = optional(data['color'] ?? null, (entry) => {
        const color = object(entry);
        return { ...shape, tint: triple(color['tint']), mode: within(color['mode'], 0, 3) as MapBorderColor['mode'] };
      });
      return {
        ...(data['roughness'] === undefined ? {} : { borderRoughness: { ...shape, roughness: finite(data['roughness']) } }),
        ...(color === null ? {} : { borderColor: color }),
      };
    });
    return {
      ...border,
      ...(source['borderRoughness'] === null ? { borderRoughness: null } : {}),
      texture: reference(source['texture'], colour),
      height: reference(source['height'], colour),
      uvSet: uvSet(source['uvSet']),
      uv: affine(source['uv']),
      correct: optional(source['correct'], colorMatrix),
      tinted: colorMatrix(source['tinted']),
      tintMask: pair(source['tintMask']),
      modelTint: flag(source['modelTint']),
      vertexColorMode: within(source['vertexColorMode'], 0, 2) as 0 | 1 | 2,
      ...(source['distanceSoftness'] === undefined ? {} : finites(source, 'distanceSoftness')),
      ...(occlusion === null ? {} : { occlusion: { levels: triple(occlusion['levels']), ...finites(occlusion, 'combine', 'replace') } }),
      ...(surface === null ? {} : { surface }),
      ...finites(source, 'heightScale', 'heightZero', 'softness', 'maskWithHeight', 'underlying', 'colorOverlay', 'colorReplace'),
      facing: optional(source['facing'], (entry) => {
        const facing = object(entry);
        return { direction: triple(facing['direction']), ...finites(facing, 'spread', 'softness') };
      }),
    };
  };

  const blendMask = (value: unknown): MapBlendMask => {
    const source = object(value);
    const softness = object(source['softness']);
    const from = member(['constant', 'maskRed', 'paintAlpha'] as const, softness['source']);
    return {
      texture: reference(source['texture'], colourOrMask),
      channel: member(['r', 'g', 'a'] as const, source['channel']),
      uv: affine(source['uv']),
      softness: from === 'constant' ? { source: from, value: finite(softness['value']) } : { source: from },
      border: optional(source['border'], (entry) => {
        const border = object(entry);
        return { ...finites(border, 'offset', 'softness', 'strength'), tint: triple(border['tint']) };
      }),
    };
  };

  const blend = (value: unknown): MapBlend => {
    const source = object(value);
    const kind = member(['height', 'mask', 'decal'] as const, source['kind']);
    if (kind === 'decal') return { kind, texture: reference(source['texture'], colour), multiply: flag(source['multiply']) };
    if (kind === 'mask') {
      return {
        kind,
        layer2: reference(source['layer2'], colour),
        layer1Uv: affine(source['layer1Uv']),
        layer2Uv: affine(source['layer2Uv']),
        tint1: triple(source['tint1']),
        tint2: triple(source['tint2']),
        mask: optional(source['mask'], blendMask),
      };
    }
    const layers = list(source['layers']).map(layer);
    check(layers.length >= 1 && layers.length <= 3);
    return {
      kind,
      newBlending: flag(source['newBlending']),
      colorTint: triple(source['colorTint']),
      modelTintAmount: finite(source['modelTintAmount']),
      layers,
      overlay: optional(source['overlay'], (entry) => {
        const overlay = object(entry);
        return {
          texture: reference(overlay['texture'], colour),
          uvSet: uvSet(overlay['uvSet']),
          uv: affine(overlay['uv']),
          layerStrength: triple(overlay['layerStrength']),
          maskStrength: triple(overlay['maskStrength']),
          ...finites(overlay, 'darkness', 'brightness'),
        };
      }),
    };
  };

  const water = (value: unknown): MapWater => {
    const source = object(value);
    const glossiness = finite(source['glossiness']);
    check(glossiness >= 0 && glossiness <= 1);
    const skyboxFade = optional(source['skyboxFade'] ?? null, (value) => {
      const fade = object(value);
      const min = pair(fade['min']), max = pair(fade['max']), range = finite(fade['range']);
      check(max[0] > min[0] && max[1] > min[1] && range > 0 && range <= 1);
      return { min, max, range };
    });
    return {
      shader: readWaterShader(source['shader'], (value) => reference(value, colour)),
      waves: reference(source['waves'], colour),
      debris: optional(source['debris'], (index) => reference(index, colour)),
      glossiness,
      ...finites(source, 'depth', 'planeOffset', 'maxDepth', 'fogStrength', 'decayStrength', 'fogShadowStrength', 'darkening', 'direction', 'speed',
        'phaseOffset', 'sharpness', 'normalStrength', 'debrisScale', 'debrisSharpness', 'debrisReflectance', 'reflectance',
        'fresnelExponent', 'specularPower'),
      fogColor: triple(source['fogColor']),
      decayColor: triple(source['decayColor']),
      waveScale: pair(source['waveScale']),
      iterations: within(source['iterations'], 1, 4),
      frequencyWeights: triple(source['frequencyWeights']),
      roughness: pair(source['roughness']),
      debrisRange: pair(source['debrisRange']),
      debrisTint: triple(source['debrisTint']),
      ...(skyboxFade === null ? {} : { skyboxFade }),
    };
  };

  const animation = (value: unknown): MapAnimation => {
    const source = object(value);
    const [columns, rows] = pair(source['grid']);
    check(Number.isSafeInteger(columns) && Number.isSafeInteger(rows) && columns > 0 && rows > 0);
    const frameSeconds = finite(source['frameSeconds']);
    check(frameSeconds > 0);
    return {
      grid: [columns, rows],
      frames: within(source['frames'], 1, columns * rows),
      frameSeconds,
      offsetSeconds: finite(source['offsetSeconds']),
    };
  };

  const foliageVolumes = list(manifest['foliage_volumes']).map((entry): MapFoliageVolume => {
    const source = object(entry);
    const dimensions = triple(source['dimensions']);
    for (const size of dimensions) within(size, 1, 256);
    check(dimensions[0] * dimensions[1] * dimensions[2] <= 64 * 64 * 256);
    return { dimensions, data: bytes(source['offset'], dimensions[0] * dimensions[1] * dimensions[2] * 4) };
  });

  const materialEffects = (value: unknown): MapMaterialEffects => {
    const effects = object(value);
    const colourIndex = (index: unknown) => reference(index, colour);
    return {
      selfIllum: optional(effects['selfIllum'], (entry) => {
        const effect = object(entry);
        return { ...finites(effect, 'brightness', 'scale', 'albedoFactor'), tint: triple(effect['tint']),
          maskTexture: optional(effect['maskTexture'], (index) => reference(index, colourOrMask)),
          scrollSpeed: pair(effect['scrollSpeed']), useSecondaryUv: flag(effect['useSecondaryUv']) };
      }),
      foliage: optional(effects['foliage'], (entry) => {
        const foliage = object(entry);
        return {
          surface: optional(foliage['surface'] ?? null, (entry) => {
            const surface = object(entry);
            return { normalRoughness: triple(surface['normalRoughness']),
              ...(surface['vertexLighting'] == null ? {} : { vertexLighting: quad(surface['vertexLighting']) }) };
          }),
          noiseMap: optional(foliage['noiseMap'], (index) => within(index, 0, foliageVolumes.length - 1)),
          wind: optional(foliage['wind'], (entry) => {
            const wind = object(entry);
            const mode = member(['sway', 'noise'] as const, wind['mode']);
            if (mode === 'sway') return { mode, sway: quad(wind['sway']), flutter: quad(wind['flutter']) };
            return { mode, useEnvWind: flag(wind['useEnvWind']), layers: tuple(wind['layers'], (entry) => {
              const layer = object(entry);
              return { scale: triple(layer['scale']), speed: triple(layer['speed']), ...finites(layer, 'strength', 'falloff') };
            }) };
          }),
        };
      }),
      ...(effects['transmissive'] === undefined ? {} : {
        transmissive: optional(effects['transmissive'], (entry) => {
          const transmissive = object(entry);
          return {
            texture: optional(transmissive['texture'] ?? null, colourIndex),
            useAlbedo: flag(transmissive['useAlbedo']),
            ...(transmissive['disableShadows'] === undefined ? {} : { disableShadows: flag(transmissive['disableShadows']) }),
          };
        }),
      }),
      waterFoamCaustics: optional(effects['waterFoamCaustics'], (entry) => {
        const effect = object(entry);
        return {
          ...finites(effect, 'causticsStrength', 'foamScale', 'foamDepth', 'foamWobble', 'debrisNormalStrength',
            'causticUvScale', 'causticDistortion', 'causticSharpness', 'causticDepthFalloff', 'causticShadowCutoff'),
          foamTexture: optional(effect['foamTexture'], colourIndex),
          debrisNormalTexture: optional(effect['debrisNormalTexture'], colourIndex),
          causticsEnabled: flag(effect['causticsEnabled']),
          foamRange: pair(effect['foamRange']), foamColor: triple(effect['foamColor']), causticsTint: triple(effect['causticsTint']),
        };
      }),
    };
  };

  const response = (value: unknown): MapMaterialResponse => {
    const source = object(value);
    const metalness = finite(source['metalness']);
    const reflectance = optional(source['reflectance'], finite);
    check(metalness >= 0 && metalness <= 1 && (reflectance === null || reflectance >= 0 && reflectance <= 1));
    return {
      effects: materialEffects(source['effects']),
      metalness, reflectance, metalnessTexture: flag(source['metalnessTexture']),
      waterRefractionLimit: optional(source['waterRefractionLimit'], finite),
      detail: list(source['detail']).map((entry): MapDetail => {
        const input = object(entry);
        const color = optional(input['color'], (index) => reference(index, colour));
        const normal = optional(input['normal'], (index) => reference(index, colour));
        check(color !== null || normal !== null);
        return {
          color, normal, layer: within(input['layer'], 0, 2),
          mask: optional(input['mask'], (index) => reference(index, colourOrMask)),
          mode: member(DETAIL_MODES, input['mode']), uv: affine(input['uv']),
          uvSet: uvSet(input['uvSet']), maskUvSet: within(input['maskUvSet'], 1, 2) as 1 | 2,
          ...finites(input, 'strength', 'blendFactor', 'blendToFull'), gamma22: flag(input['gamma22']), tint: triple(input['tint']),
        };
      }),
      glass: optional(source['glass'], (entry) => {
        const glass = object(entry);
        const opacityRange = pair(glass['opacityRange']);
        const roughness = finite(glass['roughness']);
        check(roughness >= 0 && roughness <= 1 && opacityRange.every((v) => v >= 0 && v <= 1));
        return { tint: optional(glass['tint'], (index) => reference(index, colour)), opacityRange, roughness };
      }),
      parallax: optional(source['parallax'], (entry) => {
        const parallax = object(entry);
        const layers = list(parallax['layers']);
        const emissiveFresnel = finite(parallax['emissiveFresnel']);
        check(layers.length === 2 && emissiveFresnel >= 0);
        const layer = (entry: unknown): MapParallaxLayer => {
          const layer = object(entry);
          return { color: reference(layer['color'], colour), ...finites(layer, 'offset', 'refraction'),
            blur: pair(layer['blur']), emissive: triple(layer['emissive']) };
        };
        return { mask: reference(parallax['mask'], colourOrMask), layers: [layer(layers[0]), layer(layers[1])], emissiveFresnel };
      }),
    };
  };

  const materials = list(manifest['materials']).map((value): MapMaterial => {
    const material = object(value);
    const materialResponse = response(material['response']);
    const alphaCutoffs = list(material['alphaCutoffs']).map(finite);
    const decoded: MapMaterial = {
      texture: optional(material['texture'], (index) => reference(index, colour)),
      tintMask: optional(material['tintMask'], (index) => reference(index, mask)),
      alpha: member(ALPHA_MODES, material['alpha']),
      alphaCutoff: finite(material['alphaCutoff']),
      alphaCutoffs,
      opacity: finite(material['opacity']),
      twoSided: flag(material['twoSided']),
      ...(material['dontFlipBackfaceNormals'] === undefined ? {} : { dontFlipBackfaceNormals: flag(material['dontFlipBackfaceNormals']) }),
      ...(material['noShadowCast'] === undefined ? {} : { noShadowCast: flag(material['noShadowCast']) }),
      ...(material['alphaEdgeStrength'] === undefined ? {} : finites(material, 'alphaEdgeStrength')),
      ...(material['twoTexture'] === undefined ? {} : { twoTexture: (() => {
        const layer = object(material['twoTexture']);
        return { texture: reference(layer['texture'], colour), primaryUv: affine(layer['primaryUv']),
          secondaryUv: affine(layer['secondaryUv']), offsetRate: optional(layer['offsetRate'], pair) };
      })() }),
      uvScale: pair(material['uvScale']),
      uvOffset: pair(material['uvOffset']),
      unlit: flag(material['unlit']),
      scroll: pair(material['scroll']),
      animation: optional(material['animation'], animation),
      blend: optional(material['blend'], blend),
      water: optional(material['water'], water),
      ...(material['wetness'] === undefined ? {} : { wetness: optional(material['wetness'], (entry): MapWetness => {
        const wetness = object(entry);
        return {
          ...finites(wetness, 'sedimentOpacity', 'sedimentHeight', 'puddleHeight', 'puddleStrength', 'puddleSoftness',
            'puddleRoughness', 'edgeStrength', 'edgeSpread', 'edgeSoftness', 'sheenStrength', 'horizontalTolerance',
            'underlyingHeightInfluence', 'rainStrength', 'rippleStrength'),
          waves: reference(wetness['waves'], colour),
          height: optional(wetness['height'], (entry) => {
            const height = object(entry);
            return { ...finites(height, 'scale', 'zero'), texture: reference(height['texture'], colour), uv: affine(height['uv']),
              uvSet: within(height['uvSet'], 0, 1) as 0 | 1 };
          }),
          darkening: triple(wetness['darkening']),
          sedimentTint: triple(wetness['sedimentTint']),
          verticalPuddles: flag(wetness['verticalPuddles']),
          adjustHeight: flag(wetness['adjustHeight']),
        };
      }) }),
      response: materialResponse,
      surfaceLayers: list(material['surfaceLayers']).map(surfaceLayer),
    };
    // Layer 1 of a height blend is the material's own colour, tinted per layer.
    if (decoded.blend?.kind === 'height') check(decoded.texture === decoded.blend.layers[0]!.texture && decoded.tintMask === null);
    check(decoded.water === null || decoded.blend === null);
    if (decoded.wetness) {
      check(!decoded.unlit && decoded.water === null && (decoded.wetness.height === null || decoded.blend?.kind !== 'height'));
    }
    check(materialResponse.glass === null || decoded.alpha === 'blend');
    check(materialResponse.waterRefractionLimit === null || decoded.water !== null && materialResponse.waterRefractionLimit >= 0);
    const layerCount = decoded.blend?.kind === 'height' ? decoded.blend.layers.length : 1;
    check(materialResponse.detail.every((detail, i, all) =>
      detail.layer < (detail.mode === 'lightmapped' && decoded.blend?.kind === 'mask' ? 2 : layerCount)
      && (i === 0 || all[i - 1]!.layer < detail.layer) && !decoded.unlit && decoded.water === null));
    check(alphaCutoffs.length === 0 || decoded.alpha === 'cutout' && decoded.texture !== null
      && alphaCutoffs.length >= 2 && alphaCutoffs.length <= 16
      && alphaCutoffs.length === textures[decoded.texture]!.mips.length
      && alphaCutoffs[0] === decoded.alphaCutoff && alphaCutoffs.every((value) => value > 0 && value <= 1));
    if (decoded.surfaceLayers.length > 0) {
      const layerCount = decoded.blend?.kind === 'height' ? decoded.blend.layers.length : decoded.blend?.kind === 'mask' ? 2 : 1;
      check(!decoded.unlit && decoded.water === null && decoded.surfaceLayers.length === layerCount);
      check(decoded.surfaceLayers.some((entry) => entry.normalRoughness !== null || entry.occlusion !== null));
    }
    return decoded;
  });

  const visibility = optional(manifest['visibility'] ?? null, (value): MapVisibility => {
    const source = object(value);
    const min = triple(source['min']);
    const max = triple(source['max']);
    const gridSize = finite(source['grid_size']);
    const clusterCount = within(source['cluster_count'], 3, 0x8000);
    const rowBytes = count(source['row_bytes']);
    const rowCount = count(source['row_count']);
    const skyCluster = within(source['sky_cluster'], 0, rowCount - 1);
    const sunCluster = within(source['sun_cluster'], 0, rowCount - 1);
    check(gridSize > 0 && min.every((low, i) => max[i]! > low)
      && rowBytes >= Math.ceil(clusterCount / 8) && rowCount >= clusterCount);
    const nodes = uint32s(source['nodes'], 2 * count(source['node_count']));
    const regions = uint32s(source['regions'], 2 * count(source['region_count']));
    const masks = uint32s(source['masks'], 2 * count(source['mask_count']));
    const rows = bytes(source['rows'], rowBytes * rowCount);
    const memberships = shorts(source['memberships'], count(source['membership_count']));
    check(nodes.length !== 0 && memberships.every((cluster) => cluster < clusterCount));
    for (let i = 0; i < nodes.length; i += 2) {
      const first = nodes[i]!, offset = first >>> 1;
      check((first & 1) !== 0
        ? offset + (nodes[i + 1]! & 255) <= regions.length / 2
        : offset > i / 2 && offset + 8 <= nodes.length / 2);
    }
    for (let i = 0; i < regions.length; i += 2) {
      check((regions[i]! & 0x7fff) < clusterCount && (regions[i + 1]! >>> 8) < masks.length / 2);
    }
    return { min, max, gridSize, clusterCount, rowBytes, skyCluster, sunCluster, nodes, regions, masks, rows, memberships };
  });

  const batch = (value: unknown, lightmapped: boolean, allowSections: boolean): MapBatch => {
    const source = object(value);
    const material = count(source['material']);
    // Index 65535 restarts a primitive in WebGL2, so it cannot name a vertex.
    const vertices = within(source['vertexCount'], 1, 65_535);
    const indices = count(source['indexCount']);
    check(material < materials.length && indices > 0 && indices % 3 === 0);
    check(Number.isSafeInteger(source['order']));
    const stream = (offset: unknown) => optional(offset, (from) => bytes(from, vertices * 4));
    const light = stream(source['light']);
    const lightmapUvs = optional(source['lightmapUvs'], (from) => shorts(from, vertices * 2));
    const surface = materials[material]!;
    const lit = !surface.unlit;
    check((light !== null) === lit && (lightmapUvs === null || (lit && lightmapped)));
    const triangles = shorts(source['indices'], indices);
    // A plain loop: a large map has millions of indices.
    let highest = 0;
    for (let at = 0; at < triangles.length; at += 1) if (triangles[at]! > highest) highest = triangles[at]!;
    check(highest < vertices);
    const overlay = flag(source['overlay']);
    const ranges = list(source['sections']);
    check(ranges.length === 0 || (ranges.length >= 2 && ranges.length <= 4 && allowSections && !overlay
      && surface.water === null && (surface.alpha === 'opaque' || surface.alpha === 'cutout')));
    let covered = 0;
    const sections = ranges.map((value): MapBatchSection => {
      const section = object(value);
      const indexCount = within(section['indexCount'], 3, indices);
      const min = triple(section['min']);
      const max = triple(section['max']);
      check(indexCount % 3 === 0 && min.every((low, axis) => Number.isInteger(low) && low >= 0
        && Number.isInteger(max[axis]!) && max[axis]! <= 65_535 && low <= max[axis]!));
      covered += indexCount;
      return { indexCount, min, max };
    });
    check(sections.length === 0 || covered === indices);
    const visibilityRuns = optional(source['visibilityRuns'] ?? null, (value) => {
      check(allowSections && visibility !== null);
      const [offset, length] = pair(value);
      const runs = uint32s(offset, 3 * within(length, 1, indices / 3));
      let previous = 0;
      for (let i = 0; i < runs.length; i += 3) {
        const end = runs[i]!, start = runs[i + 1]!, size = runs[i + 2]!;
        check(end > previous && end % 3 === 0 && start + size <= visibility.memberships.length);
        previous = end;
      }
      check(previous === indices);
      return runs;
    });
    return {
      material,
      overlay,
      order: source['order'] as number,
      ...(source['distanceFade'] === undefined ? {} : { distanceFade: (() => {
        const values = numbers(source['distanceFade'], 5);
        const origin = triple(values.slice(0, 3));
        const start = values[3]!, end = values[4]!;
        check(start >= 0 && end >= start && end > 0);
        return { origin, start, end };
      })() }),
      uvOrigin: pair(source['uvOrigin']),
      uvStep: pair(source['uvStep']),
      positions: shorts(source['positions'], vertices * 3),
      normals: optional(source['normals'] ?? null, (from) => bytes(from, vertices * 2)),
      uvs: shorts(source['uvs'], vertices * 2),
      uvs2: optional(source['uvs2'], (entry) => {
        const second = object(entry);
        return { origin: pair(second['origin']), step: pair(second['step']), data: shorts(second['offset'], vertices * 2) };
      }),
      tints: stream(source['tints']),
      paint: stream(source['paint']),
      colors: stream(source['colors']),
      lightmapUvs,
      light,
      indices: triangles,
      sections,
      ...(visibilityRuns === null ? {} : { visibilityRuns }),
    };
  };

  const map = grid(manifest['position']);
  const lightmapped = lighting.lightmap !== null;
  const batches = list(manifest['batches']).map((value) => batch(value, lightmapped, true));
  let lastEntityIndex = -1;
  const dynamicProps = list(manifest['dynamic_props']).map((value): MapDynamicProp => {
    const prop = object(value);
    const entityIndex = count(prop['entityIndex']);
    const classname = text(prop['classname']);
    check(entityIndex > lastEntityIndex && classname.length > 0);
    lastEntityIndex = entityIndex;
    const geometry = object(prop['geometry']);
    return {
      entityIndex,
      hammerUniqueId: optional(prop['hammerUniqueId'], text),
      kind: member(['breakable', 'rotatingDoor'] as const, prop['kind']),
      classname,
      name: optional(prop['name'], text),
      model: optional(prop['model'], text),
      pivotOrigin: triple(prop['pivotOrigin']),
      initialAngles: triple(prop['initialAngles']),
      initiallyVisible: flag(prop['initiallyVisible']),
      health: optional(prop['health'], finite),
      spawnflags: optional(prop['spawnflags'], (value) => within(value, 0, 0xffff_ffff)),
      distance: optional(prop['distance'], finite),
      ...grid(geometry['position']),
      batches: list(geometry['batches']).map((entry) => batch(entry, lightmapped, false)),
    };
  });

  const readBackdrop = (value: unknown): MapBackdrop => {
    const source = object(value);
    const size = within(source['size'], 1, MAX_BACKDROP_EDGE);
    const mips = list(source['mips']).map((entry, level) => {
      const mip = object(entry);
      const edge = Math.floor(size / 2 ** level);
      const length = count(mip['length']);
      check(edge > 0 && length === 6 * Math.ceil(edge / 4) ** 2 * 16);
      return bytes(mip['offset'], length);
    });
    check(mips.length > 0);
    return { size, mips, intensity: triple(source['intensity']), yaw: finite(source['yaw']),
      ...(source['shader'] == null ? {} : { shader: triple(source['shader']) }) };
  };
  const sky = optional(manifest['sky'], (value): MapSky => {
    const source = object(value);
    const camera = object(source['camera']);
    const scale = finite(camera['scale']);
    check(scale > 0);
    const effectTextures = new Map(Object.entries(object(source['effectTextures']))
      .map(([name, index]) => [name, reference(index, colourOrMask)] as const));
    const effects = { layers: list(object(source['effects'])['layers']).map(readSkyLayer) };
    const ambient = readAmbient(source['ambient']);
    return {
      effects, effectTextures, ambient,
      reference: triple(source['reference']),
      camera: { origin: triple(camera['origin']), scale },
      sunDirection: triple(source['sunDirection']),
      sunColor: triple(source['sunColor']),
      ...(source['fog'] === undefined ? {} : { fog: (() => {
        const fog = object(source['fog']);
        return { gradient: optional(fog['gradient'], fogLayer), cubemap: optional(fog['cubemap'], fogLayer) };
      })() }),
      ...(source['fogBackdrop'] === undefined ? {} : { fogBackdrop: readBackdrop(source['fogBackdrop']) }),
      ...grid(source['position']),
      batches: list(source['batches']).map((entry) => batch(entry, false, false)),
    };
  });

  const backdrop = optional(manifest['backdrop'], readBackdrop);
  const fogBackdrop = manifest['fog_backdrop'] === undefined ? {} : { fogBackdrop: readBackdrop(manifest['fog_backdrop']) };

  const environmentBrdf = optional(manifest['environment_brdf'], (offset) => shorts(offset, 64 * 64 * 2));
  const bakedLocalLights = list(manifest['baked_local_lights']).map(readBakedLocalLight);
  const ambient = readAmbient(manifest['ambient']);
  return { ...map, textures, materials, batches, dynamicProps, lighting, actorLighting, hasLightProbes, sky, backdrop, ...fogBackdrop, environmentBrdf,
    bakedLocalLights, ambient, foliageVolumes, ...(visibility === null ? {} : { visibility }) };
}

/** VMSC v13, written by source-assets. Vertex and index arrays are views onto the received buffer. */
export function decodeMapScene(buffer: ArrayBuffer): DecodedMapScene {
  try {
    return decode(buffer);
  } catch {
    throw new Error(t`地图文件无效，请重新生成。`);
  }
}

export function decodeMapLightProbes(buffer: ArrayBuffer): readonly MapLightProbe[] {
  check(buffer.byteLength <= 128 * 1024 * 1024);
  // oxlint-disable-next-line typescript/unbound-method -- openAssetContainer returns arrow-function closures over the buffer that never read `this`
  const { manifest, bytes, uint32s, at } = openAssetContainer(buffer, 'VLPV', 1);
  let offset = 0;
  const rawProbes = list(manifest['volumes']);
  check(rawProbes.length <= 65_535);
  const probes = rawProbes.map((value): MapLightProbe => {
    const source = object(value);
    const rows = list(source['rows']);
    check(rows.length === 3);
    const scales = triple(source['scales']), mins = triple(source['mins']), maxs = triple(source['maxs']);
    check(scales.every((v, i) => v !== 0 && maxs[i]! > mins[i]!));
    const dimensions = triple(source['dimensions']);
    check(dimensions.every((v) => Number.isInteger(v) && v > 0 && v <= 65_535));
    const cells = dimensions[0] * dimensions[1] * dimensions[2];
    const sunDimensions = triple(source['sunDimensions']);
    check(sunDimensions.every((n) => n === 1) || sunDimensions.every((n, axis) => n === dimensions[axis]));
    const irradianceSize = cells * 24;
    const sunSize = sunDimensions[0] * sunDimensions[1] * sunDimensions[2];
    check(source['irradiance'] === offset && source['sun'] === offset + irradianceSize);
    offset = Math.ceil((offset + irradianceSize + sunSize) / 4) * 4;
    return { origin: triple(source['origin']), rows: [triple(rows[0]), triple(rows[1]), triple(rows[2])],
      scales, mins, maxs, dimensions, irradiance: uint32s(source['irradiance'], cells * 6),
      sunDimensions, sun: bytes(source['sun'], sunSize) };
  });
  check(at(offset, 0) === buffer.byteLength);
  return probes;
}
