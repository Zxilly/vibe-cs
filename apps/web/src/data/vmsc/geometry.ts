/** A batch: the triangles of one material on the scene's position grid, and their vertex streams. */
import { check, count, flag, object, optional, pair, within, type BufferViews, type Pair } from './fields';
import { decodeBatchLight, type MapBatchLight } from './lighting';
import { litFromBehind, type MapMaterial } from './materials';

/** Index 65535 restarts a primitive in WebGL2, so it cannot name a vertex. */
export const MAX_BATCH_VERTICES = 65_535;

export interface MapBatch extends MapBatchLight {
  readonly material: number;
  readonly overlay: boolean;
  readonly order: number;
  readonly uvOrigin: Pair;
  readonly uvStep: Pair;
  /**
   * Four words a vertex: three in grid units, Source position = origin + q * step, then on a lit batch the unit normal
   * in Source space as two signed bytes folded onto the octahedron (map_scene/geometry.rs `octahedral`), zero on an
   * unlit one.
   */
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
  readonly indices: Uint16Array;
}

/** `lightmapped`: the batch may use the scene's lightmap. */
export function decodeBatch(value: unknown, views: BufferViews, materials: readonly MapMaterial[], lightmapped: boolean): MapBatch {
  const source = object(value);
  const material = count(source['material']);
  const vertices = within(source['vertexCount'], 1, MAX_BATCH_VERTICES);
  const indices = count(source['indexCount']);
  check(material < materials.length && indices > 0 && indices % 3 === 0);
  check(Number.isSafeInteger(source['order']));
  const stream = (offset: unknown) => optional(offset, (from) => views.bytes(from, vertices * 4));
  const data = materials[material]!;
  const light = decodeBatchLight(source, views, vertices, { lit: !data.unlit, litFromBehind: litFromBehind(data) }, lightmapped);
  const triangles = views.shorts(source['indices'], indices);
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
    positions: views.shorts(source['positions'], vertices * 4),
    uvs: views.shorts(source['uvs'], vertices * 2),
    uvs2: optional(source['uvs2'], (entry) => {
      const second = object(entry);
      return { origin: pair(second['origin']), step: pair(second['step']), data: views.shorts(second['offset'], vertices * 2) };
    }),
    tints: stream(source['tints']),
    paint: stream(source['paint']),
    colors: stream(source['colors']),
    ...light,
    indices: triangles,
  };
}
