import { t } from '@lingui/core/macro';

import {
  type AssetTexture, type TextureEncoding, check, count, finite, finites, flag, list, member, numbers, object, openAssetContainer,
  optional, within,
} from './assetContainer';

/* No Three imports: this module is loaded with the page, the renderer is not. */

export type MapTextureEncoding = Exclude<TextureEncoding, 'bc5'>;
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

export type MapTexture = AssetTexture<MapTextureEncoding>;

export interface MapLayer {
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

export interface MapWater {
  readonly waves: number;
  readonly debris: number | null;
  readonly depth: number;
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

export interface MapMaterialResponse {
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
  /** sRGB base colour; null is white, so the colour comes from the tints. */
  readonly texture: number | null;
  readonly tintMask: number | null;
  readonly alpha: MapAlphaMode;
  readonly alphaCutoff: number;
  readonly alphaCutoffs?: readonly number[];
  readonly opacity: number;
  readonly twoSided: boolean;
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
  readonly material: number;
  readonly overlay: boolean;
  readonly order: number;
  readonly uvOrigin: Pair;
  readonly uvStep: Pair;
  /** Grid units: Source position = origin + q * step. */
  readonly positions: Uint16Array;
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
  readonly weights: Five<number>;
  readonly tints: Five<Triple>;
}

/** Compiled RGBA8888 LUT, with red varying along X, green along Y and blue along Z. */
export interface MapColorCorrection {
  readonly size: number;
  readonly data: Uint8Array;
}

export interface MapExposure {
  readonly enabled: boolean;
  readonly min: number;
  readonly max: number;
  readonly speedUp: number;
  readonly speedDown: number;
  readonly biasScale: number;
}

export interface MapReflectionProbe {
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
  /** Where the map places it, in map space. */
  readonly reference: Triple;
  readonly camera: { readonly origin: Triple; readonly scale: number };
  readonly sunDirection: Triple;
  readonly sunColor: Triple;
  /** The grid of these batches, in sky space. */
  readonly origin: Triple;
  readonly step: Triple;
  readonly batches: readonly MapBatch[];
}

/** The 2D sky cube: unsigned BC6H. */
export interface MapBackdrop {
  /** Face edge of the first level. */
  readonly size: number;
  /** Level i has the edge size >> i and holds +X -X +Y -Y +Z -Z. */
  readonly mips: readonly Uint8Array[];
  readonly intensity: Triple;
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

/** Source coordinates (Z up). Batches are listed in draw order. */
export interface MapScene {
  readonly origin: Triple;
  readonly step: Triple;
  readonly textures: readonly MapTexture[];
  readonly materials: readonly MapMaterial[];
  readonly batches: readonly MapBatch[];
  readonly lighting: MapLighting;
  readonly actorLighting: MapActorLighting | null;
  readonly hasLightProbes: boolean;
  readonly sky: MapSky | null;
  readonly backdrop: MapBackdrop | null;
  readonly environmentBrdf?: Uint16Array | null;
}

const VERSION = 11;
const MAX_BACKDROP_EDGE = 512;
const REFLECTION_EDGE = 64;
const REFLECTION_MIPS = 4;
const ENCODINGS: readonly MapTextureEncoding[] = ['bc1', 'bc3', 'bc7', 'rgba8', 'r8', 'bc4', 'bc6h'];
const ALPHA_MODES: readonly MapAlphaMode[] = ['opaque', 'cutout', 'blend', 'additive', 'multiply', 'mod2x'];

/** Whether a texture of an encoding fits a slot. */
type Slot = (encoding: MapTextureEncoding) => boolean;
const colour: Slot = (encoding) => encoding === 'bc1' || encoding === 'bc3' || encoding === 'bc7' || encoding === 'rgba8';
const mask: Slot = (encoding) => encoding === 'r8';
const colourOrMask: Slot = (encoding) => colour(encoding) || mask(encoding);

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
      rows: [triple(rows[0]), triple(rows[1]), triple(rows[2])], mins, maxs, projectionMins, projectionMaxs, edgeFade, priority };
  });
  const mips = offsets.map((offset, level) => {
    const edge = (REFLECTION_EDGE >> level) * columns;
    return { edge, data: uint32s(offset, edge * edge) };
  });
  return { slices, columns, mips, probes };
}

function decode(buffer: ArrayBuffer): MapScene {
  check(buffer.byteLength <= 384 * 1024 * 1024);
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
    const range = finites(exposure, 'min', 'max', 'speedUp', 'speedDown', 'biasScale');
    check(typeof enabled === 'boolean' && range.min > 0 && range.max >= range.min
      && range.speedUp >= 0 && range.speedDown >= 0 && range.biasScale > 0);
    const fog = object(source['fog']);
    return {
      sunDirection: triple(source['sunDirection']),
      sunColor: triple(source['sunColor']),
      tonemap,
      exposure: { enabled, ...range },
      fog: { gradient: optional(fog['gradient'], fogLayer), cubemap: optional(fog['cubemap'], fogLayer) },
      localIbl: optional(source['localIbl'], (entry) => localIbl(entry, uint32s)),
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
          shadow: lightmapTexture(lightmap['shadow'], (encoding) => encoding === 'bc4' || encoding === 'bc7'),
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
    return {
      texture: reference(source['texture'], colour),
      height: reference(source['height'], colour),
      uvSet: uvSet(source['uvSet']),
      uv: affine(source['uv']),
      correct: optional(source['correct'], colorMatrix),
      tinted: colorMatrix(source['tinted']),
      tintMask: pair(source['tintMask']),
      modelTint: flag(source['modelTint']),
      vertexColorMode: within(source['vertexColorMode'], 0, 2) as 0 | 1 | 2,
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
    check(layers.length === 2 || layers.length === 3);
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
    return {
      waves: reference(source['waves'], colour),
      debris: optional(source['debris'], (index) => reference(index, colour)),
      ...finites(source, 'depth', 'maxDepth', 'fogStrength', 'decayStrength', 'fogShadowStrength', 'darkening', 'direction', 'speed',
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

  const response = (value: unknown): MapMaterialResponse => {
    const source = object(value);
    const metalness = finite(source['metalness']);
    const reflectance = optional(source['reflectance'], finite);
    check(metalness >= 0 && metalness <= 1 && (reflectance === null || reflectance >= 0 && reflectance <= 1));
    return {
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
      uvScale: pair(material['uvScale']),
      uvOffset: pair(material['uvOffset']),
      unlit: flag(material['unlit']),
      scroll: pair(material['scroll']),
      animation: optional(material['animation'], animation),
      blend: optional(material['blend'], blend),
      water: optional(material['water'], water),
      response: materialResponse,
      surfaceLayers: list(material['surfaceLayers']).map(surfaceLayer),
    };
    // Layer 1 of a height blend is the material's own colour, tinted per layer.
    if (decoded.blend?.kind === 'height') check(decoded.texture === decoded.blend.layers[0]!.texture && decoded.tintMask === null);
    check(decoded.water === null || decoded.blend === null);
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

  const batch = (value: unknown, lightmapped: boolean, sky: boolean): MapBatch => {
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
    check(ranges.length === 0 || (ranges.length >= 2 && ranges.length <= 4 && !sky && !overlay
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
    return {
      material,
      overlay,
      order: source['order'] as number,
      uvOrigin: pair(source['uvOrigin']),
      uvStep: pair(source['uvStep']),
      positions: shorts(source['positions'], vertices * 3),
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
    };
  };

  const map = grid(manifest['position']);
  const batches = list(manifest['batches']).map((value) => batch(value, lighting.lightmap !== null, false));

  const sky = optional(manifest['sky'], (value): MapSky => {
    const source = object(value);
    const camera = object(source['camera']);
    const scale = finite(camera['scale']);
    check(scale > 0);
    return {
      reference: triple(source['reference']),
      camera: { origin: triple(camera['origin']), scale },
      sunDirection: triple(source['sunDirection']),
      sunColor: triple(source['sunColor']),
      ...grid(source['position']),
      batches: list(source['batches']).map((entry) => batch(entry, false, true)),
    };
  });

  const backdrop = optional(manifest['backdrop'], (value): MapBackdrop => {
    const source = object(value);
    const size = within(source['size'], 1, MAX_BACKDROP_EDGE);
    const mips = list(source['mips']).map((entry, level) => {
      const mip = object(entry);
      const edge = Math.floor(size / 2 ** level);
      const length = count(mip['length']);
      // Six faces of 16-byte blocks.
      check(edge > 0 && length === 6 * Math.ceil(edge / 4) ** 2 * 16);
      return bytes(mip['offset'], length);
    });
    check(mips.length > 0);
    return { size, mips, intensity: triple(source['intensity']), yaw: finite(source['yaw']) };
  });

  const environmentBrdf = optional(manifest['environment_brdf'], (offset) => shorts(offset, 64 * 64 * 2));
  return { ...map, textures, materials, batches, lighting, actorLighting, hasLightProbes, sky, backdrop, environmentBrdf };
}

/** VMSC v11, written by source-assets. Vertex and index arrays are views onto the received buffer. */
export function decodeMapScene(buffer: ArrayBuffer): MapScene {
  try {
    return decode(buffer);
  } catch {
    throw new Error(t`地图文件无效，请重新生成。`);
  }
}

export function decodeMapLightProbes(buffer: ArrayBuffer): readonly MapLightProbe[] {
  check(buffer.byteLength <= 128 * 1024 * 1024);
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
