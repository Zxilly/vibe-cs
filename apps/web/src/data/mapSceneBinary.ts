import { t } from '@lingui/core/macro';

/* No Three imports: this module is loaded with the page, the renderer is not. */

export type MapTextureEncoding = 'bc1' | 'bc3' | 'bc7' | 'rgba8' | 'r8' | 'bc4' | 'bc6h';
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

export interface MapTexture {
  readonly encoding: MapTextureEncoding;
  /** Largest first; the chain usually stops at 4x4 and is uploaded exactly as listed. */
  readonly mips: readonly { readonly width: number; readonly height: number; readonly data: Uint8Array }[];
}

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

export interface MapMaterial {
  /** sRGB base colour; null is white, so the colour comes from the tints. */
  readonly texture: number | null;
  readonly tintMask: number | null;
  readonly alpha: MapAlphaMode;
  readonly alphaCutoff: number;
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
  readonly indices: Uint16Array;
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

export interface MapLighting {
  /** Source space, unit length, toward the sun. */
  readonly sunDirection: Triple;
  /** Linear; zero is no sun. */
  readonly sunColor: Triple;
  readonly tonemap: MapTonemap;
  /** Null when no batch is lightmapped: every lit batch is lit by its probe light alone. */
  readonly lightmap: {
    readonly irradiance: number;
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

/** Source coordinates (Z up). Batches are listed in draw order. */
export interface MapScene {
  readonly origin: Triple;
  readonly step: Triple;
  readonly textures: readonly MapTexture[];
  readonly materials: readonly MapMaterial[];
  readonly batches: readonly MapBatch[];
  readonly lighting: MapLighting;
  readonly sky: MapSky | null;
  readonly backdrop: MapBackdrop | null;
}

const HEADER_BYTES = 16;
const VERSION = 2;
const MAX_BACKDROP_EDGE = 512;
const ENCODINGS: readonly MapTextureEncoding[] = ['bc1', 'bc3', 'bc7', 'rgba8', 'r8', 'bc4', 'bc6h'];
const ALPHA_MODES: readonly MapAlphaMode[] = ['opaque', 'cutout', 'blend', 'additive', 'multiply', 'mod2x'];

/** Whether a texture of an encoding fits a slot. */
type Slot = (encoding: MapTextureEncoding) => boolean;
const colour: Slot = (encoding) => encoding === 'bc1' || encoding === 'bc3' || encoding === 'bc7' || encoding === 'rgba8';
const mask: Slot = (encoding) => encoding === 'r8';
const colourOrMask: Slot = (encoding) => colour(encoding) || mask(encoding);

/** The JSON as received: every member still has to be checked. */
type Raw = Record<string, unknown>;

function check(condition: boolean): asserts condition {
  if (!condition) throw new Error('Invalid VMSC');
}

function object(value: unknown): Raw {
  check(typeof value === 'object' && value !== null && !Array.isArray(value));
  return value as Raw;
}

/** A member that may be null but not left out. */
function optional<T>(value: unknown, decode: (value: unknown) => T): T | null {
  return value === null ? null : decode(value);
}

function finite(value: unknown): number {
  check(typeof value === 'number' && Number.isFinite(value));
  return value;
}

function finites<K extends string>(source: Raw, ...keys: K[]): Record<K, number> {
  return Object.fromEntries(keys.map((key) => [key, finite(source[key])])) as Record<K, number>;
}

function count(value: unknown): number {
  check(typeof value === 'number' && Number.isSafeInteger(value) && value >= 0);
  return value;
}

function within(value: unknown, low: number, high: number): number {
  const number = count(value);
  check(number >= low && number <= high);
  return number;
}

function flag(value: unknown): boolean {
  check(typeof value === 'boolean');
  return value;
}

function member<T extends string>(values: readonly T[], value: unknown): T {
  check(values.includes(value as T));
  return value as T;
}

function list(value: unknown): readonly unknown[] {
  check(Array.isArray(value));
  return value;
}

function numbers(value: unknown, length: number): number[] {
  const items = list(value);
  check(items.length === length);
  return items.map(finite);
}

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

/** A short or long mip would only surface as a GL error and a black surface. */
function mipBytes(encoding: MapTextureEncoding, width: number, height: number): number {
  if (encoding === 'r8') return width * height;
  if (encoding === 'rgba8') return width * height * 4;
  return Math.ceil(width / 4) * Math.ceil(height / 4) * (encoding === 'bc1' || encoding === 'bc4' ? 8 : 16);
}

function decode(buffer: ArrayBuffer): MapScene {
  const header = new DataView(buffer);
  // "VMSC". The CRC at offset 12 guards the Rust disk cache only.
  check(header.getUint32(0, true) === 0x43534d56 && header.getUint32(4, true) === VERSION);
  const jsonLength = header.getUint32(8, true);
  const base = HEADER_BYTES + jsonLength;
  check(jsonLength % 4 === 0 && base <= buffer.byteLength);
  const manifest = object(JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(buffer, HEADER_BYTES, jsonLength))));
  const at = (offset: unknown, length: number): number => {
    const relative = count(offset);
    check(relative % 4 === 0 && base + relative + length <= buffer.byteLength);
    return base + relative;
  };
  const bytes = (offset: unknown, length: number) => new Uint8Array(buffer, at(offset, length), length);
  const shorts = (offset: unknown, length: number) => new Uint16Array(buffer, at(offset, length * 2), length);

  const textures = list(manifest['textures']).map((value): MapTexture => {
    const texture = object(value);
    const encoding = member(ENCODINGS, texture['encoding']);
    const mips = list(texture['mips']).map((entry) => {
      const mip = object(entry);
      const width = count(mip['width']);
      const height = count(mip['height']);
      const length = count(mip['length']);
      check(width > 0 && height > 0 && length === mipBytes(encoding, width, height));
      return { width, height, data: bytes(mip['offset'], length) };
    });
    check(mips.length > 0);
    return { encoding, mips };
  });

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
    return {
      sunDirection: triple(source['sunDirection']),
      sunColor: triple(source['sunColor']),
      tonemap,
      lightmap: optional(source['lightmap'], (entry) => {
        const lightmap = object(entry);
        return {
          irradiance: lightmapTexture(lightmap['irradiance'], (encoding) => encoding === 'bc6h'),
          shadow: lightmapTexture(lightmap['shadow'], (encoding) => encoding === 'bc4' || encoding === 'bc7'),
          shadowMask: quad(lightmap['shadowMask']),
          uvScale: pair(lightmap['uvScale']),
        };
      }),
    };
  })(manifest['lighting']);

  const reference = (value: unknown, accepts: Slot): number => {
    const index = count(value);
    check(index < textures.length && !lightmaps.has(index) && accepts(textures[index]!.encoding));
    return index;
  };
  const uvSet = (value: unknown) => within(value, 0, 2) as MapUvSet;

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

  const materials = list(manifest['materials']).map((value): MapMaterial => {
    const material = object(value);
    const decoded: MapMaterial = {
      texture: optional(material['texture'], (index) => reference(index, colour)),
      tintMask: optional(material['tintMask'], (index) => reference(index, mask)),
      alpha: member(ALPHA_MODES, material['alpha']),
      alphaCutoff: finite(material['alphaCutoff']),
      opacity: finite(material['opacity']),
      twoSided: flag(material['twoSided']),
      uvScale: pair(material['uvScale']),
      uvOffset: pair(material['uvOffset']),
      unlit: flag(material['unlit']),
      scroll: pair(material['scroll']),
      animation: optional(material['animation'], animation),
      blend: optional(material['blend'], blend),
      water: optional(material['water'], water),
    };
    // Layer 1 of a height blend is the material's own colour, tinted per layer.
    if (decoded.blend?.kind === 'height') check(decoded.texture === decoded.blend.layers[0]!.texture && decoded.tintMask === null);
    check(decoded.water === null || decoded.blend === null);
    return decoded;
  });

  const batch = (value: unknown, lightmapped: boolean): MapBatch => {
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
    const lit = !materials[material]!.unlit;
    check((light !== null) === lit && (lightmapUvs === null || (lit && lightmapped)));
    const triangles = shorts(source['indices'], indices);
    // A plain loop: a large map has millions of indices.
    let highest = 0;
    for (let at = 0; at < triangles.length; at += 1) if (triangles[at]! > highest) highest = triangles[at]!;
    check(highest < vertices);
    return {
      material,
      overlay: flag(source['overlay']),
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
    };
  };

  const map = grid(manifest['position']);
  const batches = list(manifest['batches']).map((value) => batch(value, lighting.lightmap !== null));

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
      batches: list(source['batches']).map((entry) => batch(entry, false)),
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

  return { ...map, textures, materials, batches, lighting, sky, backdrop };
}

/** VMSC v2, written by source-assets. Every array is a view onto the received buffer. */
export function decodeMapScene(buffer: ArrayBuffer): MapScene {
  try {
    return decode(buffer);
  } catch {
    throw new Error(t`地图文件无效，请重新生成。`);
  }
}
