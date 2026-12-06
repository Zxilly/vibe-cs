import type { MapBatch, MapScene } from '../../data/mapSceneBinary';
import { mapBatchBounds } from './mapBatchBounds';
import type { Point3 } from './sceneMath';

const ROOF_CLEARANCE_CONFIG = {
  opaqueAlphaMode: 'opaque',
  triangleStride: 3,
} as const;

/** First opaque triangle above a point, independent of camera culling and cutaway. */
export function roofClearance(map: MapScene, position: Point3, reach: number): number {
  const x = (position[0] - map.origin[0]) / map.step[0];
  const y = (position[1] - map.origin[1]) / map.step[1];
  const z = (position[2] - map.origin[2]) / map.step[2];
  let nearest = z + reach / map.step[2];
  for (const batch of map.batches) {
    const material = map.materials[batch.material]!;
    if (batch.overlay || material.alpha !== ROOF_CLEARANCE_CONFIG.opaqueAlphaMode || material.water !== null) continue;
    if (batch.sections.length === 0) {
      const { min, max } = mapBatchBounds(batch.positions);
      if (x >= min.x && x <= max.x && y >= min.y && y <= max.y && max.z > z && min.z < nearest) {
        nearest = closestAbove(batch, 0, batch.indices.length, x, y, z, nearest);
      }
      continue;
    }
    let start = 0;
    for (const { indexCount, min, max } of batch.sections) {
      const end = start + indexCount;
      if (x >= min[0] && x <= max[0] && y >= min[1] && y <= max[1]
        && max[2] > z && min[2] < nearest) {
        nearest = closestAbove(batch, start, end, x, y, z, nearest);
      }
      start = end;
    }
  }
  return (nearest - z) * map.step[2];
}

function closestAbove(
  { positions, indices }: MapBatch, start: number, end: number,
  x: number, y: number, z: number, nearest: number,
): number {
  const { triangleStride } = ROOF_CLEARANCE_CONFIG;
  for (let index = start; index < end; index += triangleStride) {
    const a = indices[index]! * triangleStride;
    const b = indices[index + 1]! * triangleStride;
    const c = indices[index + 2]! * triangleStride;
    const ax = positions[a]!, ay = positions[a + 1]!;
    const bx = positions[b]!, by = positions[b + 1]!;
    const cx = positions[c]!, cy = positions[c + 1]!;
    if (x < Math.min(ax, bx, cx) || x > Math.max(ax, bx, cx)
      || y < Math.min(ay, by, cy) || y > Math.max(ay, by, cy)) continue;
    const determinant = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
    if (determinant === 0) continue;
    const u = ((x - ax) * (cy - ay) - (y - ay) * (cx - ax)) / determinant;
    const v = ((bx - ax) * (y - ay) - (by - ay) * (x - ax)) / determinant;
    if (u < 0 || v < 0 || u + v > 1) continue;
    const az = positions[a + 2]!;
    const height = az + u * (positions[b + 2]! - az) + v * (positions[c + 2]! - az);
    if (height > z && height < nearest) nearest = height;
  }
  return nearest;
}
