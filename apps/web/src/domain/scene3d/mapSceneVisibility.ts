import { Box3, Frustum, Matrix4, Vector3, Vector4, type Camera, type Mesh, type Plane } from 'three';

import type { MapBatch, MapBatchSection } from '../../data/mapSceneBinary';
import { sourcePoint } from './sceneMath';

export type VisibilitySurface = {
  readonly mesh: Mesh;
  readonly sections: readonly MapBatchSection[];
  readonly fade?: { readonly range: NonNullable<MapBatch['distanceFade']>; readonly opacity: { value: number } };
};
type Section = { readonly start: number; readonly count: number; readonly bounds: Box3 };
type Group = { start: number; count: number; materialIndex: number };

function worldBounds(local: Box3, world: Matrix4): Box3 {
  const box = local.clone().applyMatrix4(world);
  // Leave room for the float32 transform performed by the vertex shader.
  const extent = Math.max(box.min.length(), box.max.length());
  return box.expandByScalar(0.01 + extent * 1e-6);
}

/** Fixed draw ranges in the same buffer and order as the source batch. */
function prepare({ mesh, sections, fade }: VisibilitySurface) {
  const bounds = worldBounds(mesh.geometry.boundingBox!, mesh.matrixWorld);
  let start = 0;
  const ranges = sections.map(({ indexCount: count, min, max }): Section => {
    const local = new Box3(new Vector3(...min), new Vector3(...max));
    const section = { start, count, bounds: worldBounds(local, mesh.matrixWorld) };
    start += count;
    return section;
  });
  const groups = ranges.map((): Group => ({ start: 0, count: 0, materialIndex: 0 }));
  return { mesh, bounds, ranges, groups, fade: fade && {
    ...fade, origin: new Vector3(...sourcePoint(fade.range.origin)),
  } };
}

/** Cull static geometry in world space. One result serves both scene passes. */
export function mapVisibility(surfaces: readonly VisibilitySurface[], clipping: readonly Plane[] | null) {
  const draws = surfaces.map(prepare);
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

  return (camera: Camera): void => {
    if (draws.length === 0) return;
    camera.updateMatrixWorld();
    projection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
    if (projection.equals(lastProjection) && (clipping === null || clipping.every(({ normal, constant }, i) => {
      const last = lastPlanes![i]!;
      return normal.x === last.x && normal.y === last.y && normal.z === last.z && constant === last.w;
    }))) return;
    lastProjection.copy(projection);
    clipping?.forEach(({ normal, constant }, i) => { lastPlanes![i]!.set(normal.x, normal.y, normal.z, constant); });
    frustum.setFromProjectionMatrix(projection, camera.coordinateSystem, camera.reversedDepth);
    for (const { mesh, bounds, ranges, groups, fade } of draws) {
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
      for (const range of ranges) {
        if (!visible(range.bounds)) continue;
        const last = groups[used - 1];
        if (last !== undefined && last.start + last.count === range.start) {
          last.count += range.count;
        } else {
          const next = groups[used]!;
          next.start = range.start;
          next.count = range.count;
          active[used++] = next;
        }
      }
      active.length = used;
      mesh.visible = used > 0;
    }
  };
}
