import { Ray, Triangle, Vector3 } from 'three';

import type { MapBatch, MapScene } from '../../data/mapSceneBinary';
import { mapBatchBounds } from './mapBatchBounds';
import type { Point3 } from './sceneMath';

const GROUND_FIRE_SURFACE_CONFIG = {
  cellSize: 128,
  stepHeight: 18,
  /** Neighboring fire anchors share one geometry scan; each cached tile retains its own faces. */
  groupEdge: 4,
  levelHeight: 128,
  /** PlaceOnGround plus its radius contribution. */
  climbOffset: 5 + 0.35 * 10,
  climbProbeLiftZ: 3,
  climbMaxFloorDelta: 8,
  floorNormalZThreshold: 0.65,
  maxCachedTiles: 128,
  opaqueMaterialAlpha: 'opaque',
} as const;

const SURFACE_BUCKET = {
  floors: 'floors',
  walls: 'walls',
} as const;

const { cellSize: CELL, stepHeight: STEP, groupEdge: GROUP, levelHeight: HEIGHT } = GROUND_FIRE_SURFACE_CONFIG;
const DOWN = new Vector3(0, 0, -1);

interface SurfaceTile {
  floors: Triangle[];
  walls: Triangle[];
}

export interface FireClimbContact {
  readonly position: Point3;
  readonly normal: Point3;
}

/** The replay has floor contacts but no client particle traces. Trace nearby
 * solid render faces, independent of the current camera and cutaway. */
export class GroundFireSurface {
  private readonly tiles = new Map<string, SurfaceTile>();
  private readonly ray = new Ray();
  private readonly target = new Vector3();

  constructor(private readonly map: MapScene) {}

  land(from: Point3, x: number, y: number): number | null {
    const [sx, sy, z] = from;
    const level = Math.floor(z / HEIGHT + 0.5);
    const tile = this.tile(x, y, level);
    this.ray.origin.set(x, y, z + STEP);
    this.ray.direction.copy(DOWN);
    let floor = -Infinity;
    for (const { a, b, c } of tile.floors) {
      if (this.ray.intersectTriangle(a, b, c, false, this.target)) floor = Math.max(floor, this.target.z);
    }
    if (floor < z - STEP) return null;

    this.ray.origin.set(sx, sy, z + STEP);
    this.ray.direction.set(x - sx, y - sy, floor - z);
    const reach = this.ray.direction.lengthSq();
    if (reach === 0) return floor;
    this.ray.direction.normalize();
    // Every offset is smaller than a tile; the segment crosses at most four.
    const crossed = new Set([tile, this.tile(sx, sy, level), this.tile(sx, y, level), this.tile(x, sy, level)]);
    for (const { walls } of crossed) {
      for (const { a, b, c } of walls) {
        if (this.ray.intersectTriangle(a, b, c, false, this.target)
          && this.target.distanceToSquared(this.ray.origin) < reach) return null;
      }
    }
    return floor;
  }

  /** First intersection along a particle step in Source coordinates. */
  trace(from: Point3, to: Point3): number | null {
    return this.segment(from, to, false)?.fraction ?? null;
  }

  /** Find the exposed face at the foot of a wall or stair riser. */
  climbContact(from: Point3, x: number, y: number): FireClimbContact | null {
    const { climbProbeLiftZ, climbOffset, climbMaxFloorDelta } = GROUND_FIRE_SURFACE_CONFIG;
    const probeZ = from[2] + climbProbeLiftZ;
    const hit = this.segment([from[0], from[1], probeZ], [x, y, probeZ], true);
    if (!hit) return null;
    const wallX = from[0] + (x - from[0]) * hit.fraction;
    const wallY = from[1] + (y - from[1]) * hit.fraction;
    const { x: nx, y: ny } = hit.face.getNormal(this.target);
    const sign = nx * (x - from[0]) + ny * (y - from[1]) > 0 ? -1 : 1;
    const length = Math.hypot(nx, ny);
    const normal: Point3 = [sign * nx / length, sign * ny / length, 0];
    const px = wallX + climbOffset * normal[0], py = wallY + climbOffset * normal[1];
    const floor = this.land(from, px, py);
    if (floor === null || Math.abs(floor - from[2]) > climbMaxFloorDelta) return null;
    return { position: [px, py, floor + climbProbeLiftZ], normal };
  }

  private segment(from: Point3, to: Point3, wallsOnly: boolean): { fraction: number; face: Triangle } | null {
    const [x, y, z] = from;
    this.ray.origin.set(x, y, z);
    this.ray.direction.set(to[0] - x, to[1] - y, to[2] - z);
    const length = this.ray.direction.length();
    if (length === 0) return null;
    this.ray.direction.divideScalar(length);
    let nearest = Infinity;
    let face: Triangle | undefined;
    for (let level = Math.floor(Math.min(z, to[2]) / HEIGHT + 0.5); level <= Math.floor(Math.max(z, to[2]) / HEIGHT + 0.5); level++) {
      for (let ty = Math.floor(Math.min(y, to[1]) / CELL); ty <= Math.floor(Math.max(y, to[1]) / CELL); ty++) {
        for (let tx = Math.floor(Math.min(x, to[0]) / CELL); tx <= Math.floor(Math.max(x, to[0]) / CELL); tx++) {
          const { floors, walls } = this.tile(tx * CELL, ty * CELL, level);
          for (const faces of wallsOnly ? [walls] : [floors, walls]) for (const triangle of faces) {
            const { a, b, c } = triangle;
            if (this.ray.intersectTriangle(a, b, c, false, this.target)) {
              const distance = this.target.distanceTo(this.ray.origin);
              if (distance > 0 && distance <= length && distance < nearest) {
                nearest = distance;
                face = triangle;
              }
            }
          }
        }
      }
    }
    return face ? { fraction: nearest / length, face } : null;
  }

  private tile(x: number, y: number, level: number): SurfaceTile {
    const tx = Math.floor(x / CELL), ty = Math.floor(y / CELL);
    const key = `${tx},${ty},${level}`;
    const cached = this.tiles.get(key);
    if (cached) return cached;
    const gx = tx - GROUP / 2, gy = ty - GROUP / 2;
    const { origin, step } = this.map;
    const xCuts = Array.from({ length: GROUP + 1 }, (_, i) => ((gx + i) * CELL - origin[0]) / step[0]);
    const yCuts = Array.from({ length: GROUP + 1 }, (_, i) => ((gy + i) * CELL - origin[1]) / step[1]);
    const lx = xCuts[0]!, hx = xCuts[GROUP]!, ly = yCuts[0]!, hy = yCuts[GROUP]!;
    // Accepted floors lie within one step of the flame. Wall rays can reach two steps above it.
    const lz = Math.floor(((level - 0.5) * HEIGHT - STEP - origin[2]) / step[2]);
    const hz = Math.ceil(((level + 0.5) * HEIGHT + 2 * STEP - origin[2]) / step[2]);
    const cells = Array.from({ length: GROUP * GROUP }, (): SurfaceTile => ({ floors: [], walls: [] }));
    const vertex = (positions: Uint16Array, i: number) => new Vector3(
      positions[i]! * step[0] + origin[0], positions[i + 1]! * step[1] + origin[1], positions[i + 2]! * step[2] + origin[2]);
    const normal = new Vector3();
    const collect = ({ positions, indices }: MapBatch, begin: number, end: number) => {
      for (let i = begin; i < end; i += 3) {
        const a = 3 * indices[i]!, b = 3 * indices[i + 1]!, c = 3 * indices[i + 2]!;
        const x0 = positions[a]!, x1 = positions[b]!, x2 = positions[c]!;
        if ((x0 < lx && x1 < lx && x2 < lx) || (x0 > hx && x1 > hx && x2 > hx)) continue;
        const y0 = positions[a + 1]!, y1 = positions[b + 1]!, y2 = positions[c + 1]!;
        if ((y0 < ly && y1 < ly && y2 < ly) || (y0 > hy && y1 > hy && y2 > hy)) continue;
        const z0 = positions[a + 2]!, z1 = positions[b + 2]!, z2 = positions[c + 2]!;
        if ((z0 < lz && z1 < lz && z2 < lz) || (z0 > hz && z1 > hz && z2 > hz)) continue;
        const minX = Math.min(x0, x1, x2), maxX = Math.max(x0, x1, x2);
        const minY = Math.min(y0, y1, y2), maxY = Math.max(y0, y1, y2);
        const tri = new Triangle(vertex(positions, a), vertex(positions, b), vertex(positions, c));
        const kind = Math.abs(tri.getNormal(normal).z) > GROUND_FIRE_SURFACE_CONFIG.floorNormalZThreshold
          ? SURFACE_BUCKET.floors
          : SURFACE_BUCKET.walls;
        for (let j = 0; j < GROUP; j++) {
          if (minY > yCuts[j + 1]! || maxY < yCuts[j]!) continue;
          for (let k = 0; k < GROUP; k++) {
            if (minX <= xCuts[k + 1]! && maxX >= xCuts[k]!) cells[j * GROUP + k]![kind].push(tri);
          }
        }
      }
    };
    for (const batch of this.map.batches) {
      const material = this.map.materials[batch.material]!;
      if (batch.overlay || material.alpha !== GROUND_FIRE_SURFACE_CONFIG.opaqueMaterialAlpha || material.water !== null) continue;
      if (batch.sections.length === 0) {
        const { min, max } = mapBatchBounds(batch.positions);
        if (max.z >= lz && min.z <= hz && max.x >= lx && min.x <= hx && max.y >= ly && min.y <= hy) collect(batch, 0, batch.indices.length);
      } else {
        let start = 0;
        for (const { min, max, indexCount } of batch.sections) {
          if (max[2] >= lz && min[2] <= hz && max[0] >= lx && min[0] <= hx && max[1] >= ly && min[1] <= hy) collect(batch, start, start + indexCount);
          start += indexCount;
        }
      }
    }
    for (let j = 0; j < GROUP; j++) {
      for (let k = 0; k < GROUP; k++) {
        const tileKey = `${gx + k},${gy + j},${level}`;
        if (this.tiles.has(tileKey)) continue;
        if (this.tiles.size >= GROUND_FIRE_SURFACE_CONFIG.maxCachedTiles) this.tiles.delete(this.tiles.keys().next().value!);
        this.tiles.set(tileKey, cells[j * GROUP + k]!);
      }
    }
    return cells[(ty - gy) * GROUP + tx - gx]!;
  }
}
