import { t } from '@lingui/core/macro';

/* No Three imports: this module is loaded with the page, the renderer is not. */

export type MapTextureEncoding = 'bc1' | 'bc3' | 'bc7' | 'rgba8' | 'r8';
export type MapAlphaMode = 'opaque' | 'cutout' | 'blend' | 'additive' | 'multiply' | 'mod2x';
type Pair = readonly [number, number];
type Triple = readonly [number, number, number];

export interface MapTexture {
  readonly encoding: MapTextureEncoding;
  /** Largest first; the chain usually stops at 4x4 and is uploaded exactly as listed. */
  readonly mips: readonly { readonly width: number; readonly height: number; readonly data: Uint8Array }[];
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
  /** sRGB tint and linear alpha per vertex; null means untinted. */
  readonly tints: Uint8Array | null;
  readonly indices: Uint16Array;
}

/** Source coordinates (Z up). Batches are listed in draw order. */
export interface MapScene {
  readonly origin: Triple;
  readonly step: Triple;
  readonly textures: readonly MapTexture[];
  readonly materials: readonly MapMaterial[];
  readonly batches: readonly MapBatch[];
}

const HEADER_BYTES = 16;
const ENCODINGS: readonly MapTextureEncoding[] = ['bc1', 'bc3', 'bc7', 'rgba8', 'r8'];
const ALPHA_MODES: readonly MapAlphaMode[] = ['opaque', 'cutout', 'blend', 'additive', 'multiply', 'mod2x'];

/** The JSON as received: every member still has to be checked. */
type Raw<T> = { readonly [K in keyof T]?: unknown };

function check(condition: boolean): asserts condition {
  if (!condition) throw new Error('Invalid VMSC');
}

function finite(value: unknown): number {
  check(typeof value === 'number' && Number.isFinite(value));
  return value;
}

function count(value: unknown): number {
  check(typeof value === 'number' && Number.isSafeInteger(value) && value >= 0);
  return value;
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

function pair(value: unknown): Pair {
  const items = list(value);
  check(items.length === 2);
  return [finite(items[0]), finite(items[1])];
}

function triple(value: unknown): Triple {
  const items = list(value);
  check(items.length === 3);
  return [finite(items[0]), finite(items[1]), finite(items[2])];
}

/** A short or long mip would only surface as a GL error and a black surface. */
function mipBytes(encoding: MapTextureEncoding, width: number, height: number): number {
  if (encoding === 'r8') return width * height;
  if (encoding === 'rgba8') return width * height * 4;
  return Math.ceil(width / 4) * Math.ceil(height / 4) * (encoding === 'bc1' ? 8 : 16);
}

function decode(buffer: ArrayBuffer): MapScene {
  const header = new DataView(buffer);
  // "VMSC", version 1. The CRC at offset 12 guards the Rust disk cache only.
  check(header.getUint32(0, true) === 0x43534d56 && header.getUint32(4, true) === 1);
  const jsonLength = header.getUint32(8, true);
  const base = HEADER_BYTES + jsonLength;
  check(jsonLength % 4 === 0 && base <= buffer.byteLength);
  const manifest = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(buffer, HEADER_BYTES, jsonLength))) as
    Raw<{ position: unknown; textures: unknown; materials: unknown; batches: unknown }>;
  const at = (offset: unknown, length: number): number => {
    const relative = count(offset);
    check(relative % 4 === 0 && base + relative + length <= buffer.byteLength);
    return base + relative;
  };

  const grid = manifest.position as Raw<{ origin: Triple; step: Triple }>;
  const step = triple(grid.step);
  check(step.every((value) => value > 0));

  const textures = list(manifest.textures).map((value): MapTexture => {
    const texture = value as Raw<MapTexture>;
    const encoding = member(ENCODINGS, texture.encoding);
    const mips = list(texture.mips).map((entry) => {
      const mip = entry as Raw<{ width: number; height: number; offset: number; length: number }>;
      const width = count(mip.width);
      const height = count(mip.height);
      const length = count(mip.length);
      check(width > 0 && height > 0 && length === mipBytes(encoding, width, height));
      return { width, height, data: new Uint8Array(buffer, at(mip.offset, length), length) };
    });
    check(mips.length > 0);
    return { encoding, mips };
  });

  const reference = (value: unknown, mask: boolean): number | null => {
    if (value === null) return null;
    const index = count(value);
    check(index < textures.length && (textures[index]!.encoding === 'r8') === mask);
    return index;
  };
  const materials = list(manifest.materials).map((value): MapMaterial => {
    const material = value as Raw<MapMaterial>;
    return {
      texture: reference(material.texture, false),
      tintMask: reference(material.tintMask, true),
      alpha: member(ALPHA_MODES, material.alpha),
      alphaCutoff: finite(material.alphaCutoff),
      opacity: finite(material.opacity),
      twoSided: flag(material.twoSided),
      uvScale: pair(material.uvScale),
      uvOffset: pair(material.uvOffset),
    };
  });

  const batches = list(manifest.batches).map((value): MapBatch => {
    const batch = value as Raw<MapBatch & { vertexCount: number; indexCount: number }>;
    const material = count(batch.material);
    const vertices = count(batch.vertexCount);
    const indices = count(batch.indexCount);
    // Index 65535 restarts a primitive in WebGL2, so it cannot name a vertex.
    check(material < materials.length && vertices >= 1 && vertices <= 65_535 && indices % 3 === 0);
    check(Number.isSafeInteger(batch.order));
    return {
      material,
      overlay: flag(batch.overlay),
      order: batch.order as number,
      uvOrigin: pair(batch.uvOrigin),
      uvStep: pair(batch.uvStep),
      positions: new Uint16Array(buffer, at(batch.positions, vertices * 6), vertices * 3),
      uvs: new Uint16Array(buffer, at(batch.uvs, vertices * 4), vertices * 2),
      tints: batch.tints === null ? null : new Uint8Array(buffer, at(batch.tints, vertices * 4), vertices * 4),
      indices: new Uint16Array(buffer, at(batch.indices, indices * 2), indices),
    };
  });

  return { origin: triple(grid.origin), step, textures, materials, batches };
}

/** VMSC v1, written by source-assets. Every array is a view onto the received buffer. */
export function decodeMapScene(buffer: ArrayBuffer): MapScene {
  try {
    return decode(buffer);
  } catch {
    throw new Error(t`地图文件无效，请重新生成。`);
  }
}
