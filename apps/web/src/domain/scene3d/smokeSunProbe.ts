import { DataUtils } from 'three';

import type { MapSunProbe } from '../../data/mapSceneBinary';
import type { Point3 } from './sceneMath';
import { SMOKE_CELL, SMOKE_EDGE } from './smokeGrid';

type Axis = { origin: number; dx: number; dy: number; dz: number; extent: number };

function boxDistance(a: number, b: number, c: number, axes: readonly Axis[]): number {
  const x = Math.max(-a, a - 1, 0) * axes[0]!.extent;
  const y = Math.max(-b, b - 1, 0) * axes[1]!.extent;
  const z = Math.max(-c, c - 1, 0) * axes[2]!.extent;
  return x * x + y * y + z * z;
}

interface ProjectedBox {
  probe: MapSunProbe;
  axes: readonly Axis[];
  constant: number | null;
}

function sunlight(box: ProjectedBox, u: number, v: number, w: number): number {
  if (box.constant !== null) return box.constant;
  const { data, dimensions: [nx, ny, nz] } = box.probe;
  const tx = Math.max(0, Math.min(nx - 1, u * nx - 0.5));
  const ty = Math.max(0, Math.min(ny - 1, v * ny - 0.5));
  const tz = Math.max(0, Math.min(nz - 1, w * nz - 0.5));
  const x0 = Math.floor(tx), y0 = Math.floor(ty), z0 = Math.floor(tz);
  const lo = x0 + nx * (y0 + ny * z0);
  const sx = Math.min(x0 + 1, nx - 1) - x0;
  const sy = (Math.min(y0 + 1, ny - 1) - y0) * nx;
  const sz = (Math.min(z0 + 1, nz - 1) - z0) * nx * ny;
  const fx = tx - x0, fy = ty - y0, fz = tz - z0;
  const lowerFront = data[lo]! * (1 - fx) + data[lo + sx]! * fx;
  const lowerBack = data[lo + sy]! * (1 - fx) + data[lo + sy + sx]! * fx;
  const upperFront = data[lo + sz]! * (1 - fx) + data[lo + sz + sx]! * fx;
  const upperBack = data[lo + sz + sy]! * (1 - fx) + data[lo + sz + sy + sx]! * fx;
  const lower = lowerFront * (1 - fy) + lowerBack * fy;
  const upper = upperFront * (1 - fy) + upperBack * fy;
  return DataUtils.toHalfFloat((lower * (1 - fz) + upper * fz) / 255);
}

/** The installed smoke lighting compute samples each 20-unit cell at its center. */
export function bakeSmokeSun(probes: readonly MapSunProbe[], center: Point3, target: Uint16Array): void {
  const half = (SMOKE_EDGE - 1) * 0.5;
  const boxes: ProjectedBox[] = probes.map((probe) => ({
    probe,
    constant: probe.data.length === 1 ? DataUtils.toHalfFloat(probe.data[0]! / 255) : null,
    axes: probe.rows.map((row, i) => {
      const extent = (probe.maxs[i]! - probe.mins[i]!) * probe.scales[i]!;
      const mid = (row[0] * (center[0] - probe.origin[0]) + row[1] * (center[1] - probe.origin[1])
        + row[2] * (center[2] - probe.origin[2]) - probe.mins[i]! * probe.scales[i]!) / extent;
      const dx = row[0] * SMOKE_CELL / extent;
      const dy = row[1] * SMOKE_CELL / extent;
      const dz = row[2] * SMOKE_CELL / extent;
      return { origin: mid - half * (dx + dy + dz), dx, dy, dz, extent };
    }),
  }));
  if (!boxes.length) {
    target.fill(0x3c00);
    return;
  }
  const tile = 8;
  const radius = (tile - 1) * 0.5;
  const diameter = 2 * Math.sqrt(3) * radius * SMOKE_CELL;
  const distances = new Float64Array(boxes.length);
  for (let z = 0; z < SMOKE_EDGE; z += tile) {
    for (let y = 0; y < SMOKE_EDGE; y += tile) {
      for (let x = 0; x < SMOKE_EDGE; x += tile) {
        let nearest = Infinity;
        let covering = -1;
        for (let i = 0; i < boxes.length; i++) {
          const axes = boxes[i]!.axes;
          const local = axes.map((a) => a.origin + (x + radius) * a.dx + (y + radius) * a.dy + (z + radius) * a.dz);
          const distance = Math.sqrt(boxDistance(local[0]!, local[1]!, local[2]!, axes));
          distances[i] = distance;
          nearest = Math.min(nearest, distance);
          if (axes.every((a, axis) => {
            const reach = radius * (Math.abs(a.dx) + Math.abs(a.dy) + Math.abs(a.dz));
            return local[axis]! - reach >= 0 && local[axis]! + reach <= 1;
          })) {
            covering = i;
            break;
          }
        }
        // Box distance changes by at most the distance travelled. A farther box
        // cannot win anywhere in the tile. Containment takes priority in map order.
        const candidates = covering < 0
          ? boxes.filter((_, i) => distances[i]! <= nearest + diameter)
          : boxes.slice(0, covering + 1).filter((_, i) => distances[i]! <= diameter * 0.5);
        const single = candidates.length === 1 ? candidates[0] : undefined;
        for (let iz = z; iz < z + tile; iz++) {
          for (let iy = y; iy < y + tile; iy++) {
            const row = SMOKE_EDGE * (iy + SMOKE_EDGE * iz);
            if (single?.constant != null) {
              target.fill(single.constant, row + x, row + x + tile);
              continue;
            }
            if (single) {
              const a = single.axes[0]!, b = single.axes[1]!, c = single.axes[2]!;
              let u = a.origin + x * a.dx + iy * a.dy + iz * a.dz;
              let v = b.origin + x * b.dx + iy * b.dy + iz * b.dz;
              let w = c.origin + x * c.dx + iy * c.dy + iz * c.dz;
              for (let ix = x; ix < x + tile; ix++, u += a.dx, v += b.dx, w += c.dx) {
                target[row + ix] = sunlight(single, u, v, w);
              }
              continue;
            }
            for (let ix = x; ix < x + tile; ix++) {
              let best = Infinity;
              let selected = candidates[0]!;
              let selectedU = 0, selectedV = 0, selectedW = 0;
              for (const box of candidates) {
                const a = box.axes[0]!, b = box.axes[1]!, c = box.axes[2]!;
                const u = a.origin + ix * a.dx + iy * a.dy + iz * a.dz;
                const v = b.origin + ix * b.dx + iy * b.dy + iz * b.dz;
                const w = c.origin + ix * c.dx + iy * c.dy + iz * c.dz;
                const distance = boxDistance(u, v, w, box.axes);
                if (distance >= best) continue;
                best = distance;
                selected = box;
                selectedU = u;
                selectedV = v;
                selectedW = w;
                if (distance === 0) break;
              }
              target[row + ix] = sunlight(selected, selectedU, selectedV, selectedW);
            }
          }
        }
      }
    }
  }
}

// A replay seek can recreate a volume at a previously visited detonation center.
// Keep at most 64 CPU fields (4 MiB) per map. Volumes own their GPU textures.
const mapFields = new WeakMap<readonly MapSunProbe[], Map<string, Uint16Array<ArrayBuffer>>>();

export function smokeSunField(probes: readonly MapSunProbe[], center: Point3): Uint16Array<ArrayBuffer> {
  let fields = mapFields.get(probes);
  if (!fields) {
    fields = new Map();
    mapFields.set(probes, fields);
  }
  const key = center.join(',');
  let data = fields.get(key);
  if (data) fields.delete(key);
  else {
    data = new Uint16Array(SMOKE_EDGE ** 3);
    bakeSmokeSun(probes, center, data);
    if (fields.size === 64) fields.delete(fields.keys().next().value!);
  }
  fields.set(key, data);
  return data;
}
