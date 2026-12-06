import { DataUtils } from 'three';

import type { MapLightProbe } from '../../data/mapSceneBinary';
import type { Point3 } from './sceneMath';
import { SMOKE_CELL, SMOKE_EDGE } from './smokeGrid';

const SMOKE_LIGHT_PROBE_CONFIG = {
  rgbaChannels: 4,
  irradianceFaces: 6,
  negativeFaceOffset: 3,
  trilinearCorners: 8,
  tileEdge: 8,
  /** Keep at most 32 CPU fields (8 MiB) per map for replay seeks. */
  maxCachedFields: 32,
  /** IEEE 754 half-float encoding for 1.0 (unshadowed daylight fallback). */
  halfFloatOne: 0x3c00,
  sunByteScale: 255,
  rgb9e5: {
    exponentValues: 32,
    exponentBias: 24,
    exponentShift: 27,
    mantissaMask: 0x1ff,
    greenShift: 9,
    blueShift: 18,
  },
} as const;

type Axis = { origin: number; dx: number; dy: number; dz: number; extent: number };

function boxDistance(a: number, b: number, c: number, axes: readonly Axis[]): number {
  const x = Math.max(-a, a - 1, 0) * axes[0]!.extent;
  const y = Math.max(-b, b - 1, 0) * axes[1]!.extent;
  const z = Math.max(-c, c - 1, 0) * axes[2]!.extent;
  return x * x + y * y + z * z;
}

interface ProjectedBox {
  probe: MapLightProbe;
  axes: readonly Axis[];
}

// Smoke cell directions are fixed in Source XYZ for every 32-cubed volume.
const halfEdge = (SMOKE_EDGE - 1) * 0.5;
const directions = new Float32Array(SMOKE_EDGE ** 3 * 3);
const faces = new Uint8Array(directions.length);
for (let cell = 0; cell < SMOKE_EDGE ** 3; cell++) {
  const x = (cell % SMOKE_EDGE) - halfEdge;
  const y = (Math.floor(cell / SMOKE_EDGE) % SMOKE_EDGE) - halfEdge;
  const z = Math.floor(cell / (SMOKE_EDGE ** 2)) - halfEdge;
  const lengthSquared = x * x + y * y + z * z;
  const offset = 3 * cell;
  directions[offset] = x * x / lengthSquared;
  directions[offset + 1] = y * y / lengthSquared;
  directions[offset + 2] = z * z / lengthSquared;
  faces[offset] = x < 0 ? SMOKE_LIGHT_PROBE_CONFIG.negativeFaceOffset : 0;
  faces[offset + 1] = y < 0 ? SMOKE_LIGHT_PROBE_CONFIG.negativeFaceOffset + 1 : 1;
  faces[offset + 2] = z < 0 ? SMOKE_LIGHT_PROBE_CONFIG.negativeFaceOffset + 2 : 2;
}

const sharedExponent = Float64Array.from(
  { length: SMOKE_LIGHT_PROBE_CONFIG.rgb9e5.exponentValues },
  (_, i) => 2 ** (i - SMOKE_LIGHT_PROBE_CONFIG.rgb9e5.exponentBias),
);

function sampleLight(box: ProjectedBox, u: number, v: number, w: number, cell: number, target: Uint16Array): void {
  const { irradiance, sun, dimensions: [nx, ny, nz] } = box.probe;
  const tx = Math.max(0, Math.min(nx - 1, u * nx - 0.5));
  const ty = Math.max(0, Math.min(ny - 1, v * ny - 0.5));
  const tz = Math.max(0, Math.min(nz - 1, w * nz - 0.5));
  const x0 = Math.floor(tx);
  const y0 = Math.floor(ty);
  const z0 = Math.floor(tz);
  const base = x0 + nx * (y0 + ny * z0);
  const dx = Math.min(x0 + 1, nx - 1) - x0;
  const dy = (Math.min(y0 + 1, ny - 1) - y0) * nx;
  const dz = (Math.min(z0 + 1, nz - 1) - z0) * nx * ny;
  const fx = tx - x0;
  const fy = ty - y0;
  const fz = tz - z0;
  let r = 0;
  let g = 0;
  let b = 0;
  let visibility = 0;
  const direction = cell * 3;
  const faceX = faces[direction]!;
  const faceY = faces[direction + 1]!;
  const faceZ = faces[direction + 2]!;
  const weightX = directions[direction]!;
  const weightY = directions[direction + 1]!;
  const weightZ = directions[direction + 2]!;
  const {
    rgbaChannels,
    irradianceFaces,
    trilinearCorners,
    sunByteScale,
    rgb9e5: { exponentShift, mantissaMask, greenShift, blueShift },
  } = SMOKE_LIGHT_PROBE_CONFIG;
  for (let corner = 0; corner < trilinearCorners; corner++) {
    const weight = (corner & 1 ? fx : 1 - fx) * (corner & 2 ? fy : 1 - fy) * (corner & 4 ? fz : 1 - fz);
    if (weight === 0) continue;
    const index = base + (corner & 1 ? dx : 0) + (corner & 2 ? dy : 0) + (corner & 4 ? dz : 0);
    if (sun.length > 1) visibility += weight * sun[index]!;
    const baseWord = index * irradianceFaces;
    const wx = irradiance[baseWord + faceX]!;
    const wy = irradiance[baseWord + faceY]!;
    const wz = irradiance[baseWord + faceZ]!;
    const kx = sharedExponent[wx >>> exponentShift]! * weightX * weight;
    const ky = sharedExponent[wy >>> exponentShift]! * weightY * weight;
    const kz = sharedExponent[wz >>> exponentShift]! * weightZ * weight;
    r += (wx & mantissaMask) * kx + (wy & mantissaMask) * ky + (wz & mantissaMask) * kz;
    g += ((wx >>> greenShift) & mantissaMask) * kx + ((wy >>> greenShift) & mantissaMask) * ky + ((wz >>> greenShift) & mantissaMask) * kz;
    b += ((wx >>> blueShift) & mantissaMask) * kx + ((wy >>> blueShift) & mantissaMask) * ky + ((wz >>> blueShift) & mantissaMask) * kz;
  }
  target[rgbaChannels * cell] = DataUtils.toHalfFloat(r);
  target[rgbaChannels * cell + 1] = DataUtils.toHalfFloat(g);
  target[rgbaChannels * cell + 2] = DataUtils.toHalfFloat(b);
  target[rgbaChannels * cell + 3] = DataUtils.toHalfFloat((sun.length === 1 ? sun[0]! : visibility) / sunByteScale);
}

/** The installed smoke lighting compute samples each 20-unit cell at its center. */
export function bakeSmokeLight(probes: readonly MapLightProbe[], center: Point3, target: Uint16Array): void {
  const half = (SMOKE_EDGE - 1) * 0.5;
  const boxes: ProjectedBox[] = probes.map((probe) => ({
    probe,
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
    target.fill(SMOKE_LIGHT_PROBE_CONFIG.halfFloatOne);
    return;
  }
  const tile = SMOKE_LIGHT_PROBE_CONFIG.tileEdge;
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
            if (single) {
              const a = single.axes[0]!, b = single.axes[1]!, c = single.axes[2]!;
              let u = a.origin + x * a.dx + iy * a.dy + iz * a.dz;
              let v = b.origin + x * b.dx + iy * b.dy + iz * b.dz;
              let w = c.origin + x * c.dx + iy * c.dy + iz * c.dz;
              for (let ix = x; ix < x + tile; ix++, u += a.dx, v += b.dx, w += c.dx) {
                sampleLight(single, u, v, w, row + ix, target);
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
              sampleLight(selected, selectedU, selectedV, selectedW, row + ix, target);
            }
          }
        }
      }
    }
  }
}

// A replay seek can recreate a volume at a previously visited detonation center.
// Keep at most 32 CPU fields (8 MiB) per map. Volumes own their GPU textures.
const mapFields = new WeakMap<readonly MapLightProbe[], Map<string, Uint16Array<ArrayBuffer>>>();

export function smokeLightField(probes: readonly MapLightProbe[], center: Point3): Uint16Array<ArrayBuffer> {
  let fields = mapFields.get(probes);
  if (!fields) {
    fields = new Map();
    mapFields.set(probes, fields);
  }
  const key = center.join(',');
  let data = fields.get(key);
  if (data) fields.delete(key);
  else {
    data = new Uint16Array(SMOKE_EDGE ** 3 * SMOKE_LIGHT_PROBE_CONFIG.rgbaChannels);
    bakeSmokeLight(probes, center, data);
    if (fields.size === SMOKE_LIGHT_PROBE_CONFIG.maxCachedFields) fields.delete(fields.keys().next().value!);
  }
  fields.set(key, data);
  return data;
}
