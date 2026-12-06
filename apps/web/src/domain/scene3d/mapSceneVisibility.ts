import {
  Box3, BufferAttribute, DynamicDrawUsage, Frustum, Matrix4, Vector3, Vector4,
  type BufferGeometry, type Camera, type Mesh, type Plane,
} from 'three';

import type { MapBatch, MapBatchSection, MapVisibility } from '../../data/mapSceneBinary';
import { sourcePoint } from './sceneMath';

const MAP_VISIBILITY_CONFIG = {
  worldBoundsBaseEpsilon: 0.01,
  worldBoundsRelativeEpsilon: 1e-6,
  visibilityRunStride: 3,
  pvsNodeStride: 2,
  pvsLeafFlagBit: 1,
  pvsRegionCountMask: 0xff,
  pvsRegionStride: 2,
  pvsMaskShift: 8,
  pvsClusterMask: 0x7fff,
  pvsWordShift: 5,
  pvsWordBitMask: 31,
  pvsByteShift: 3,
  pvsByteBitMask: 7,
  matrixTranslationIndex: { x: 12, y: 13, z: 14 },
} as const;

export type VisibilitySurface = {
  readonly mesh: Mesh;
  readonly sections: readonly MapBatchSection[];
  readonly visibilityRuns?: Uint32Array;
  readonly pvsOnly?: boolean;
  readonly fade?: { readonly range: NonNullable<MapBatch['distanceFade']>; readonly opacity: { value: number } };
};
type Section = { readonly start: number; readonly count: number; readonly bounds: Box3 };
type Group = { start: number; count: number; materialIndex: number };

/** Keep render order when packing surviving ranges into a single submission.
 * The shadow geometry retains its own binding to the immutable source index. */
function viewIndices(geometry: BufferGeometry, capacity: number) {
  const original = geometry.index!.array as Uint16Array;
  const compacted = original.slice();
  const index = new BufferAttribute(compacted, 1).setUsage(DynamicDrawUsage);
  geometry.setIndex(index);
  const saved = new Uint32Array(capacity * 2);
  const group: Group = { start: 0, count: 0, materialIndex: 0 };
  let packedCount = 0, dirtyEnd = 0;
  const upload = (count: number) => {
    index.clearUpdateRanges();
    index.addUpdateRange(0, count);
    index.needsUpdate = true;
  };
  return (groups: Group[], used: number, pvs: boolean): void => {
    if (pvs && (used > 1 || (used === 1 && packedCount > 0))) {
      let changed = used !== packedCount;
      for (let i = 0; i < used && !changed; i++) {
        const { start, count } = groups[i]!;
        changed = start !== saved[i * 2] || count !== saved[i * 2 + 1];
      }
      if (changed) {
        let end = 0;
        for (let i = 0; i < used; i++) {
          const { start, count } = groups[i]!;
          compacted.set(original.subarray(start, start + count), end);
          end += count;
          saved[i * 2] = start;
          saved[i * 2 + 1] = count;
        }
        group.count = end;
        packedCount = used;
        dirtyEnd = Math.max(dirtyEnd, end);
        upload(end);
      }
      geometry.groups[0] = group;
      geometry.groups.length = 1;
    } else if (!pvs && packedCount > 0) {
      // Only the packed prefix ever differs from the full original stream.
      compacted.set(original.subarray(0, dirtyEnd));
      upload(dirtyEnd);
      packedCount = 0;
      dirtyEnd = 0;
    }
  };
}

function worldBounds(local: Box3, world: Matrix4): Box3 {
  const box = local.clone().applyMatrix4(world);
  // Leave room for the float32 transform performed by the vertex shader.
  const extent = Math.max(box.min.length(), box.max.length());
  return box.expandByScalar(MAP_VISIBILITY_CONFIG.worldBoundsBaseEpsilon + extent * MAP_VISIBILITY_CONFIG.worldBoundsRelativeEpsilon);
}

/** Fixed draw ranges in the same buffer and order as the source batch. */
function prepare({ mesh, sections, fade, visibilityRuns, pvsOnly }: VisibilitySurface) {
  const bounds = worldBounds(mesh.geometry.boundingBox!, mesh.matrixWorld);
  let start = 0;
  const ranges = sections.map(({ indexCount: count, min, max }): Section => {
    const local = new Box3(new Vector3(...min), new Vector3(...max));
    const section = { start, count, bounds: worldBounds(local, mesh.matrixWorld) };
    start += count;
    return section;
  });
  const groupCount = ranges.length + (visibilityRuns?.length ?? 0) / MAP_VISIBILITY_CONFIG.visibilityRunStride;
  const groups = Array.from({ length: groupCount }, (): Group => ({ start: 0, count: 0, materialIndex: 0 }));
  if (ranges.length === 0 && visibilityRuns !== undefined) {
    ranges.push({ start: 0, count: mesh.geometry.index!.count, bounds });
  }
  const pack = visibilityRuns !== undefined && groupCount > 1 ? viewIndices(mesh.geometry, groupCount) : null;
  return { mesh, bounds, ranges, groups, visibilityRuns, pvsOnly, pack, fade: fade && {
    ...fade, origin: new Vector3(...sourcePoint(fade.range.origin)),
  } };
}

/** A camera cell can span multiple native clusters. Reuse a row for their union. */
export function mapPvsQuery(visibility: MapVisibility) {
  const { min, max, nodes, regions, masks, rows, rowBytes } = visibility;
  const lo = [0, 0, 0], hi = [0, 0, 0], point = [0, 0, 0];
  const union = new Uint8Array(rowBytes);
  let lastNode = -1, lastBit = -1, lastRow: Uint8Array | null = null;
  const octant = () => {
    let child = 0;
    for (let axis = 0; axis < 3; axis++) {
      const mid = (lo[axis]! + hi[axis]!) * 0.5;
      if (point[axis]! > mid) {
        child |= 1 << axis;
        lo[axis] = mid;
      } else {
        hi[axis] = mid;
      }
    }
    return child;
  };
  return (x: number, y: number, z: number): Uint8Array | null => {
    if (!(x >= min[0] && x <= max[0] && y >= min[1] && y <= max[1] && z >= min[2] && z <= max[2])) return null;
    point[0] = x;
    point[1] = y;
    point[2] = z;
    for (let axis = 0; axis < 3; axis++) {
      lo[axis] = min[axis]!;
      hi[axis] = max[axis]!;
    }
    const {
      pvsNodeStride, pvsLeafFlagBit, pvsRegionCountMask, pvsRegionStride,
      pvsMaskShift, pvsClusterMask, pvsWordShift, pvsWordBitMask,
    } = MAP_VISIBILITY_CONFIG;
    let node = 0, first = nodes[0]!;
    while ((first & pvsLeafFlagBit) === 0) {
      node = (first >>> 1) + octant();
      first = nodes[node * pvsNodeStride]!;
    }
    const regionCount = nodes[node * pvsNodeStride + 1]! & pvsRegionCountMask;
    if (regionCount === 0) return null;
    const coarse = octant(), fine = octant();
    const bit = (coarse & 1) * 2 + (coarse & 2) * 4 + (coarse & 4) * 8
      + (fine & 1) + (fine & 2) * 2 + (fine & 4) * 4;
    if (node === lastNode && bit === lastBit) return lastRow;
    lastNode = node;
    lastBit = bit;
    lastRow = null;
    const start = (first >>> 1) * pvsRegionStride;
    for (let at = start; at < start + pvsRegionStride * regionCount; at += pvsRegionStride) {
      const mask = (regions[at + 1]! >>> pvsMaskShift) * pvsRegionStride;
      if ((masks[mask + (bit >>> pvsWordShift)]! & (1 << (bit & pvsWordBitMask))) === 0) continue;
      const cluster = regions[at]! & pvsClusterMask;
      const offset = cluster * rowBytes;
      if (lastRow === null) {
        lastRow = rows.subarray(offset, offset + rowBytes);
      } else {
        if (lastRow !== union) union.set(lastRow);
        for (let i = 0; i < rowBytes; i++) union[i] = union[i]! | rows[offset + i]!;
        lastRow = union;
      }
    }
    return lastRow;
  };
}

function inPvs(row: Uint8Array, memberships: Uint16Array, start: number, count: number): boolean {
  if (count === 0) return true;
  const { pvsByteShift, pvsByteBitMask } = MAP_VISIBILITY_CONFIG;
  for (let i = start; i < start + count; i++) {
    const cluster = memberships[i]!;
    if (cluster === 0 || (row[cluster >>> pvsByteShift]! & (1 << (cluster & pvsByteBitMask))) !== 0) return true;
  }
  return false;
}

/** Cull static geometry in world space. One result serves both scene passes. */
export function mapVisibility(
  surfaces: readonly VisibilitySurface[], clipping: readonly Plane[] | null, visibility?: MapVisibility,
) {
  const draws = surfaces.map(prepare);
  const query = visibility === undefined ? null : mapPvsQuery(visibility);
  const world = new Box3();
  if (query !== null) for (const { bounds } of draws) world.union(bounds);
  const cut = () => clipping?.some(({ normal, constant }) => {
    const x = normal.x < 0 ? world.max.x : world.min.x;
    const y = normal.y < 0 ? world.max.y : world.min.y;
    const z = normal.z < 0 ? world.max.z : world.min.z;
    return normal.x * x + normal.y * y + normal.z * z + constant < 0;
  });
  const projection = new Matrix4();
  const lastProjection = new Matrix4();
  const lastPlanes = clipping?.map(() => new Vector4(0, 0, 0, Number.NaN));
  const frustum = new Frustum();
  const visible = (box: Box3) => {
    if (!frustum.intersectsBox(box)) return false;
    if (clipping === null) return true;
    for (const { normal, constant } of clipping) {
      const x = normal.x >= 0 ? box.max.x : box.min.x;
      const y = normal.y >= 0 ? box.max.y : box.min.y;
      const z = normal.z >= 0 ? box.max.z : box.min.z;
      if (normal.x * x + normal.y * y + normal.z * z + constant < 0) return false;
    }
    return true;
  };

  let usedPvs = false;
  return (camera: Camera): boolean => {
    if (draws.length === 0) return false;
    camera.updateMatrixWorld();
    projection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
    if (projection.equals(lastProjection) && (clipping === null || clipping.every(({ normal, constant }, i) => {
      const last = lastPlanes![i]!;
      return normal.x === last.x && normal.y === last.y && normal.z === last.z && constant === last.w;
    }))) return usedPvs;
    lastProjection.copy(projection);
    clipping?.forEach(({ normal, constant }, i) => { lastPlanes![i]!.set(normal.x, normal.y, normal.z, constant); });
    frustum.setFromProjectionMatrix(projection, camera.coordinateSystem, camera.reversedDepth);
    const eye = camera.matrixWorld.elements;
    const { x: eyeX, y: eyeY, z: eyeZ } = MAP_VISIBILITY_CONFIG.matrixTranslationIndex;
    const row = query !== null && !cut() ? query(eye[eyeX], -eye[eyeZ], eye[eyeY]) : null;
    usedPvs = row !== null;
    for (const { mesh, bounds, ranges, groups, visibilityRuns, pvsOnly, pack, fade } of draws) {
      if (pvsOnly) {
        mesh.frustumCulled = row === null;
        if (row === null) {
          mesh.visible = true;
          const active = mesh.geometry.groups;
          const group = groups[0]!;
          group.start = 0;
          group.count = mesh.geometry.index!.count;
          active[0] = group;
          active.length = 1;
          pack?.(groups, 1, false);
          continue;
        }
      }
      if (fade !== undefined) {
        const { start, end } = fade.range;
        const distance = fade.origin.distanceTo(camera.position);
        fade.opacity.value = distance >= end ? 0 : distance <= start ? 1 : (end - distance) / (end - start);
      }
      mesh.visible = (fade === undefined || fade.opacity.value > 0) && visible(bounds);
      if (!mesh.visible || ranges.length === 0) continue;

      // Each surviving contiguous run is one draw. Keep its original ordering
      // and identical streams, material, and UV transform.
      const active = mesh.geometry.groups;
      let used = 0;
      const append = (start: number, end: number) => {
        const last = groups[used - 1];
        if (last !== undefined && last.start + last.count === start) {
          last.count = end - last.start;
        } else {
          const next = groups[used]!;
          next.start = start;
          next.count = end - start;
          active[used++] = next;
        }
      };
      let run = 0;
      for (const range of ranges) {
        if (!visible(range.bounds)) continue;
        const end = range.start + range.count;
        if (row === null || visibilityRuns === undefined) {
          append(range.start, end);
          continue;
        }
        const { visibilityRunStride } = MAP_VISIBILITY_CONFIG;
        while (visibilityRuns[run]! <= range.start) run += visibilityRunStride;
        let start = range.start;
        while (start < end) {
          const runEnd = visibilityRuns[run]!;
          const next = Math.min(runEnd, end);
          if (inPvs(row, visibility!.memberships, visibilityRuns[run + 1]!, visibilityRuns[run + 2]!)) append(start, next);
          if (next === runEnd) run += visibilityRunStride;
          start = next;
        }
      }
      active.length = used;
      mesh.visible = used > 0;
      pack?.(groups, used, row !== null);
    }
    return usedPvs;
  };
}
