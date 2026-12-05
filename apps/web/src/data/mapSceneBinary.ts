import { t } from '@lingui/core/macro';

import { check, count, grid, list, object, optional, type BufferViews, type Triple } from './vmsc/fields';
import { decodeFog, type MapFog } from './vmsc/fog';
import { decodeBatch, type MapBatch } from './vmsc/geometry';
import { decodeLighting, type MapLighting } from './vmsc/lighting';
import { decodeMaterial, type MapMaterial } from './vmsc/materials';
import { decodePost, type MapPost } from './vmsc/post';
import { decodeBackdrop, decodeCube, decodeSky, type MapBackdrop, type MapCube, type MapSky } from './vmsc/sky';
import { createTextureRefs, decodeTextures, type MapTexture } from './vmsc/textures';

/* No Three imports: this module and data/vmsc are loaded with the page, the renderer is not. */

/** Source coordinates (Z up). Batches are listed in draw order. */
export interface MapScene {
  readonly origin: Triple;
  readonly step: Triple;
  readonly textures: readonly MapTexture[];
  readonly materials: readonly MapMaterial[];
  readonly batches: readonly MapBatch[];
  readonly lighting: MapLighting;
  readonly post: MapPost;
  readonly sky: MapSky | null;
  /** The sky, fog and reflection cubes, which the parts below index. */
  readonly cubes: readonly MapCube[];
  readonly backdrop: MapBackdrop | null;
  readonly fog: MapFog;
}

const HEADER_BYTES = 16;
const VERSION = 8;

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
  const views: BufferViews = {
    bytes: (offset, length) => new Uint8Array(buffer, at(offset, length), length),
    shorts: (offset, length) => new Uint16Array(buffer, at(offset, length * 2), length),
  };

  // In data order: the lighting claims its atlases before any material references a texture, and every batch
  // needs its material and whether the scene is lightmapped.
  const textures = decodeTextures(manifest['textures'], views);
  const refs = createTextureRefs(textures);
  const lighting = decodeLighting(manifest['lighting'], refs, (index) => textures[index]!.encoding);
  const post = decodePost(manifest['post'], views);
  const materials = list(manifest['materials']).map((value) => decodeMaterial(value, refs));
  const map = grid(manifest['position']);
  const batches = list(manifest['batches']).map((value) => decodeBatch(value, views, materials, lighting.lightmap !== null));
  const sky = optional(manifest['sky'], (value) => decodeSky(value, (entry) => decodeBatch(entry, views, materials, false)));
  const cubes = list(manifest['cubes']).map((value) => decodeCube(value, views));
  check(materials.every(({ water }) => water?.capture == null || water.capture.cube < cubes.length));
  const backdrop = optional(manifest['backdrop'], (value) => decodeBackdrop(value, cubes.length));
  const fog = decodeFog(manifest['fog'], cubes.length);
  return { ...map, textures, materials, batches, lighting, post, sky, cubes, backdrop, fog };
}

/**
 * VMSC v8, written by source-assets. Every array is a view onto the received buffer.
 * The runtime validates what it serves, so a rejection here means the reader and
 * the writer disagree, and rebuilding gives the same bytes. The cause is the failed check.
 */
export function decodeMapScene(buffer: ArrayBuffer): MapScene {
  try {
    return decode(buffer);
  } catch (error) {
    throw new Error(t`无法读取地图文件。`, { cause: error });
  }
}
