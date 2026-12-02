import type { MapScene } from '../../data/mapSceneBinary';
import { roofClearance } from './mapRoof';
import { SMOKE_CELL, SMOKE_EDGE, type SmokeVoxelRuns } from './smokeGrid';
import type { Point3 } from './sceneMath';

export const SMOKE_BLAST_SECONDS = 3.85;
export const SMOKE_BLAST_LIGHT_SECONDS = 5.6;
const MIN_SMOKE_AGE = 0.4;
const DIRECT_LIGHT_END = 4.45;
const OPENING_START = 0.082;
const OPENING_END = 0.145;
const OPEN_AIR_REFILL_START = 2.65;
const APERTURE_RIM_END = 3.55;
const COVERED_REFILL_START = 1.05;
const COVERED_REFILL_END = 1.94;
const OPEN_AIR_RADIUS = 179;
const COVERED_RADIUS = 265;
const ROOF_REACH = 280;
const RADIAL_FEATHER = 60;
const HEIGHT_FEATHER = 23;
const HEIGHT_RISE = 22;
const SIDE_REACH = 250;
const COVERED_APERTURE_REACH = 285;
const MIN_BYTE_REMOVAL = 0.5 / 255;
const OCCUPIED_REACH = Math.sqrt(3) * SMOKE_CELL * SMOKE_EDGE / 2;
const MAX_CACHED_CLOUDS = 16;
const MAX_CACHED_RUNS = SMOKE_EDGE ** 3;
const MAX_RECENT_SHAPES = 64;
const MAX_RECENT_RUNS = 16_384;

export interface SmokeBlast {
  readonly tick: number;
  readonly position: Point3;
}

type Runs = [start: number, length: number, density: number][];
type HorizontalAxis = readonly [x: number, y: number];

interface ActiveBlast {
  readonly blast: SmokeBlast;
  readonly strength: number;
  readonly cover: number;
  readonly exteriorLift: number;
  readonly exteriorRim: number;
  readonly coveredLift: number;
  readonly coveredRim: number;
}

export interface SmokeBlastLight {
  readonly position: Point3;
  readonly direct: number;
  readonly ambient: number;
  readonly cover: number;
  readonly upperBand: number;
}

interface CachedBlast {
  readonly active: readonly ActiveBlast[];
  readonly source: SmokeVoxelRuns;
  readonly origin: Point3;
  readonly smokeStartTick: number;
  readonly blasts: readonly SmokeBlast[];
  readonly tick: number;
  readonly tickRate: number;
  readonly result: SmokeVoxelRuns;
}

function append(runs: Runs, start: number, length: number, density: number): void {
  if (length <= 0 || density === 0) return;
  const previous = runs.at(-1);
  if (previous && previous[0] + previous[1] === start && previous[2] === density) previous[1] += length;
  else runs.push([start, length, density]);
}

function axisBounds(positions: Float64Array, offset: number, reach: number): [number, number] {
  let first = 0;
  let last = SMOKE_EDGE - 1;
  while (first <= last && Math.abs(positions[offset + first]!) > reach) first += 1;
  while (last >= first && Math.abs(positions[offset + last]!) > reach) last -= 1;
  return [first, last];
}

function smoothstep(from: number, to: number, value: number): number {
  const t = Math.min(1, Math.max(0, (value - from) / (to - from)));
  return t * t * (3 - 2 * t);
}

/** Recover the corridor axis from the low, collision-shaped smoke around the detonation. */
function apertureAxis(runs: SmokeVoxelRuns, origin: Point3, blast: Point3): HorizontalAxis | null {
  const offsetX = origin[0] - blast[0] - SMOKE_CELL * (SMOKE_EDGE - 1) / 2;
  const offsetY = origin[1] - blast[1] - SMOKE_CELL * (SMOKE_EDGE - 1) / 2;
  const offsetZ = origin[2] - blast[2] - SMOKE_CELL * (SMOKE_EDGE - 1) / 2;
  let weight = 0, sumX = 0, sumY = 0, sumXX = 0, sumXY = 0, sumYY = 0;
  for (const [start, length, density] of runs) {
    for (let index = start; index < start + length; index += 1) {
      const row = Math.floor(index / SMOKE_EDGE);
      const z = offsetZ + SMOKE_CELL * Math.floor(row / SMOKE_EDGE);
      if (z < -50 || z > 100) continue;
      const x = offsetX + SMOKE_CELL * (index % SMOKE_EDGE);
      const y = offsetY + SMOKE_CELL * (row % SMOKE_EDGE);
      if (x * x + y * y > SIDE_REACH * SIDE_REACH) continue;
      weight += density;
      sumX += density * x;
      sumY += density * y;
      sumXX += density * x * x;
      sumXY += density * x * y;
      sumYY += density * y * y;
    }
  }
  if (weight === 0) return null;
  const xx = sumXX - sumX * sumX / weight;
  const yy = sumYY - sumY * sumY / weight;
  const xy = sumXY - sumX * sumY / weight;
  // An isotropic or point-like cloud doesn't establish a corridor.
  if (Math.hypot(xx - yy, 2 * xy) <= 0.10 * (xx + yy)) return null;
  const angle = Math.atan2(2 * xy, xx - yy) * 0.5;
  const x = Math.cos(angle), y = Math.sin(angle);
  return x * sumX + y * sumY < 0 ? [-x, -y] : [x, y];
}

function attenuate(
  runs: SmokeVoxelRuns, origin: Point3, shape: ActiveBlast, positions: Float64Array, portal: HorizontalAxis | null,
): SmokeVoxelRuns {
  const { blast: { position: blast }, strength, cover, exteriorLift, exteriorRim, coveredLift, coveredRim } = shape;
  const reach = OPEN_AIR_RADIUS + (COVERED_RADIUS - OPEN_AIR_RADIUS) * cover;
  const baseHeight = 24 - 3 * cover;
  const reachSquared = reach * reach;
  const rimActive = exteriorRim + coveredRim > MIN_BYTE_REMOVAL;
  const maxReach = portal !== null ? COVERED_APERTURE_REACH : rimActive ? Math.max(reach, SIDE_REACH) : reach;
  const maxReachSquared = maxReach * maxReach;
  const mainFloor = baseHeight + Math.min(0, exteriorLift) - 10;
  const lowest = portal !== null ? -174 : rimActive ? Math.min(mainFloor, 6) : mainFloor;
  const ux = origin[0] - blast[0];
  const uy = origin[1] - blast[1];
  const axisLength = Math.hypot(ux, uy);
  const coveredSide = axisLength > 0 && coveredRim > MIN_BYTE_REMOVAL;
  for (let axis = 0; axis < 3; axis += 1) {
    for (let index = 0; index < SMOKE_EDGE; index += 1) {
      positions[axis * SMOKE_EDGE + index] = origin[axis]!
        + SMOKE_CELL * (index - (SMOKE_EDGE - 1) / 2) - blast[axis]!;
    }
  }
  const [firstX, lastX] = axisBounds(positions, 0, maxReach);
  const [firstY, lastY] = axisBounds(positions, SMOKE_EDGE, maxReach);
  const [firstZ, lastZ] = axisBounds(positions, 2 * SMOKE_EDGE, maxReach);
  if (firstX > lastX || firstY > lastY || firstZ > lastZ) return runs;

  const weighted: Runs = [];
  const featherStart = reach - RADIAL_FEATHER;
  let changed = false;
  for (const [start, length, density] of runs) {
    const end = start + length;
    for (let index = start; index < end;) {
      const row = Math.floor(index / SMOKE_EDGE);
      const rowEnd = Math.min(end, (row + 1) * SMOKE_EDGE);
      const y = row % SMOKE_EDGE;
      const z = Math.floor(row / SMOKE_EDGE);
      const dz = positions[2 * SMOKE_EDGE + z]!;
      if (y < firstY || y > lastY || z < firstZ || z > lastZ || dz <= lowest) {
        append(weighted, index, rowEnd - index, density);
      } else {
        const base = row * SMOKE_EDGE;
        const from = Math.min(rowEnd, Math.max(index, base + firstX));
        const to = Math.max(from, Math.min(rowEnd, base + lastX + 1));
        const dy = positions[SMOKE_EDGE + y]!;
        const dySquared = dy * dy;
        const rowSquared = dySquared + dz * dz;
        const edgeLift = exteriorLift * (1 - smoothstep(50, 95, dz));
        const lowBand = portal !== null ? 1 - smoothstep(79, 110, dz) : 0;
        const rimBand = exteriorRim > MIN_BYTE_REMOVAL ? 1 - smoothstep(66, 104, dz) : 0;
        const sideBand = coveredSide ? 1 - smoothstep(49, 66, dz) : 0;
        append(weighted, index, from - index, density);
        for (let point = from; point < to; point += 1) {
          const dx = positions[point - base]!;
          const distanceSquared = dx * dx + rowSquared;
          let value = density;
          if (distanceSquared < maxReachSquared) {
            const horizontalSquared = dx * dx + dySquared;
            const horizontal = rimBand > 0 || sideBand > 0 ? Math.sqrt(horizontalSquared) : 0;
            const height = baseHeight + HEIGHT_RISE * horizontalSquared / reachSquared + edgeLift;
            const edge = 10 * Math.sin(dx * 0.043 + dy * 0.022) * Math.cos(dy * 0.037 - dx * 0.024 + dz * 0.028);
            const distance = Math.sqrt(distanceSquared);
            const above = smoothstep(height, height + HEIGHT_FEATHER, dz + edge);
            const inside = 1 - smoothstep(featherStart, reach, distance);
            let removal = strength * inside * above;
            if (portal !== null && lowBand > 0) {
              const axial = dx * portal[0] + dy * portal[1];
              const across = Math.abs(dx * portal[1] - dy * portal[0]);
              const middle = smoothstep(-16, 7, dz + 0.55 * axial) * (1 - smoothstep(47, 85, across));
              const reach = 1 - smoothstep(215, COVERED_APERTURE_REACH, distance);
              removal = Math.max(removal, coveredLift * reach * middle * lowBand);
            }
            if (rimBand > 0) {
              const rim = smoothstep(105, 155, horizontal) * (1 - smoothstep(195, SIDE_REACH, distance));
              const side = smoothstep(18, 42, dz + edge) * rimBand;
              removal = Math.max(removal, rim * side * exteriorRim);
            }
            if (sideBand > 0 && horizontal > 0) {
              const upstream = smoothstep(0.76, 0.95, -(dx * ux + dy * uy) / (axisLength * horizontal));
              const rim = smoothstep(64, 95, horizontal) * (1 - smoothstep(155, 205, distance));
              const side = smoothstep(16, 32, dz + edge) * sideBand;
              removal = Math.max(removal, coveredRim * rim * side * upstream);
            }
            value = Math.round(density * (1 - removal));
          }
          changed ||= value !== density;
          append(weighted, point, 1, value);
        }
        append(weighted, to, rowEnd - to, density);
      }
      index = rowEnd;
    }
  }
  return changed ? weighted : runs;
}

/** Intersect two attenuations of the same source. Omitted cells have zero density. */
function minimumRuns(first: SmokeVoxelRuns, second: SmokeVoxelRuns): SmokeVoxelRuns {
  const result: Runs = [];
  for (let left = 0, right = 0; left < first.length && right < second.length;) {
    const [a, countA, densityA] = first[left]!;
    const [b, countB, densityB] = second[right]!;
    const endA = a + countA;
    const endB = b + countB;
    const start = Math.max(a, b);
    append(result, start, Math.min(endA, endB) - start, Math.min(densityA, densityB));
    if (endA <= endB) left += 1;
    if (endB <= endA) right += 1;
  }
  return result;
}

function samePoint(left: Point3, right: Point3): boolean {
  return left[0] === right[0] && left[1] === right[1] && left[2] === right[2];
}

function sameRuns(a: SmokeVoxelRuns, b: SmokeVoxelRuns): boolean {
  return a.length === b.length && a.every(([start, length, density], index) => {
    const run = b[index]!;
    return run[0] === start && run[1] === length && run[2] === density;
  });
}

/** Shares the rounded density between the volume and its sunlight projection. */
export class SmokeBlastField {
  private readonly positions = new Float64Array(3 * SMOKE_EDGE);
  private readonly latest = new Map<string, CachedBlast>();
  private readonly sourceKeys = new WeakMap<SmokeVoxelRuns, number>();
  private nextSourceKey = 0;
  private readonly cover = new WeakMap<SmokeBlast, number>();
  private readonly portals = new WeakMap<SmokeBlast, WeakMap<SmokeVoxelRuns, { origin: Point3; axis: HorizontalAxis | null }>>();
  private readonly recent = new Map<number, SmokeVoxelRuns>();
  private runCount = 0;
  private recentRunCount = 0;

  constructor(private readonly map: MapScene | null = null) {}

  /** Lower smoke can remain optically disturbed after its aperture refills. */
  light(origin: Point3, smokeStartTick: number, blasts: readonly SmokeBlast[], tick: number, tickRate: number): SmokeBlastLight | null {
    let result: SmokeBlastLight | null = null;
    let strongest = 0;
    for (const blast of blasts) {
      const age = (tick - blast.tick) / tickRate;
      if (age <= 0.02 || age >= SMOKE_BLAST_LIGHT_SECONDS || blast.tick - smokeStartTick < MIN_SMOKE_AGE * tickRate) continue;
      const [x, y, z] = blast.position;
      if (Math.hypot(origin[0] - x, origin[1] - y, origin[2] - z) > SIDE_REACH + OCCUPIED_REACH) continue;
      const cover = this.roofCover(blast);
      const exposed = 1 - cover;
      const directTail = 1 - smoothstep(3.15, DIRECT_LIGHT_END, age);
      const direct = 0.95 * exposed * smoothstep(0.02, 0.09, age) * directTail;
      // The covered cavity returns to its unperturbed probe light before the exterior tail.
      const interior = 0.57 * smoothstep(0.075, 0.15, age) * (1 - smoothstep(2.8, 3.95, age));
      const ambientTail = 1 - smoothstep(5.0, SMOKE_BLAST_LIGHT_SECONDS, age);
      const exterior = smoothstep(0.065, 0.145, age) * ambientTail
        * (0.38 - 0.29 * smoothstep(1.95, 2.85, age) + 0.07 * smoothstep(3.15, 3.9, age));
      const ambient = cover * interior + exposed * exterior;
      const strength = Math.max(direct, ambient);
      if (strength > strongest) {
        // The initial disturbance reaches higher into the exposed plume.
        const upperBand = exposed * (1 - Math.min(1, Math.max(0, (age - 0.075) / 0.175)));
        result = { position: blast.position, direct, ambient, cover, upperBand };
        strongest = strength;
      }
    }
    return result;
  }

  private roofCover(blast: SmokeBlast): number {
    let cover = this.cover.get(blast);
    if (cover === undefined) {
      const clearance = this.map === null ? ROOF_REACH : roofClearance(this.map, blast.position, ROOF_REACH);
      cover = 1 - smoothstep(150, ROOF_REACH, clearance);
      this.cover.set(blast, cover);
    }
    return cover;
  }

  private portal(source: SmokeVoxelRuns, origin: Point3, blast: SmokeBlast): HorizontalAxis | null {
    let fields = this.portals.get(blast);
    if (fields === undefined) this.portals.set(blast, fields = new WeakMap());
    const previous = fields.get(source);
    if (previous && samePoint(previous.origin, origin)) return previous.axis;
    const axis = apertureAxis(source, origin, blast.position);
    fields.set(source, { origin, axis });
    return axis;
  }

  runs(
    id: string, source: SmokeVoxelRuns, origin: Point3, smokeStartTick: number,
    blasts: readonly SmokeBlast[], tick: number, tickRate: number,
  ): SmokeVoxelRuns {
    if (!blasts.length || !source.length) return source;
    let sourceKey = this.sourceKeys.get(source);
    if (sourceKey === undefined) this.sourceKeys.set(source, sourceKey = this.nextSourceKey++);
    // Both journal endpoints and channels can be sampled for the same cloud on every frame.
    const key = `${id}:${sourceKey}`;
    const previous = this.latest.get(key);
    if (previous && previous.source === source && previous.tick === tick && previous.tickRate === tickRate
      && previous.smokeStartTick === smokeStartTick && samePoint(previous.origin, origin)
      && previous.blasts.length === blasts.length && blasts.every((blast, index) => {
        const cached = previous.blasts[index]!;
        return blast.tick === cached.tick && samePoint(blast.position, cached.position);
      })) return previous.result;

    const active: ActiveBlast[] = [];
    // Byte-valued aperture geometry follows the replay's server tick. The journal's
    // endpoint blend and the optical envelope still follow the fractional playhead.
    const phaseTick = Math.floor(tick);
    for (const blast of blasts) {
      const age = (phaseTick - blast.tick) / tickRate;
      if (age <= OPENING_START || age >= SMOKE_BLAST_SECONDS || blast.tick - smokeStartTick < MIN_SMOKE_AGE * tickRate) continue;
      const [x, y, z] = blast.position;
      const [ox, oy, oz] = origin;
      if (Math.hypot(ox - x, oy - y, oz - z) > COVERED_APERTURE_REACH + OCCUPIED_REACH) continue;
      const cover = this.roofCover(blast);
      const refillStart = OPEN_AIR_REFILL_START + (COVERED_REFILL_START - OPEN_AIR_REFILL_START) * cover;
      const refillEnd = SMOKE_BLAST_SECONDS + (COVERED_REFILL_END - SMOKE_BLAST_SECONDS) * cover;
      // A fully open exterior core has no residual cells to shade along the ray.
      const strength = (1 - 0.02 * cover) * smoothstep(OPENING_START, OPENING_END, age) * (1 - smoothstep(refillStart, refillEnd, age));
      const openAir = 1 - cover;
      // The exterior aperture first drops into the lower layer, then rejoins the
      // sustained opening while the outer rim catches up.
      const earlyDrop = 50 * (1 - smoothstep(0.35, 0.75, age));
      const height = 18 * (1 - smoothstep(0.16, 0.85, age)) - 15 * smoothstep(0.12, 0.96, age) - earlyDrop;
      // Three-unit bands preserve both authored endpoints and keep adjacent
      // server ticks from uploading slightly different byte grids and shadows.
      const exteriorLift = openAir * (18 - 3 * Math.round((18 - height) / 3));
      const exteriorRim = 0.96 * openAir * smoothstep(0.62, 1.95, age) * (1 - smoothstep(3, APERTURE_RIM_END, age));
      const coveredLift = 0.98 * cover * smoothstep(0.22, 0.50, age) * (1 - smoothstep(1, 1.3, age));
      const coveredRim = 0.60 * cover * smoothstep(1.05, 2.3, age) * (1 - smoothstep(2.7, APERTURE_RIM_END, age));
      if (Math.max(strength, exteriorRim, coveredRim) <= MIN_BYTE_REMOVAL) continue;
      active.push({ blast, strength, cover, exteriorLift, exteriorRim, coveredLift, coveredRim });
    }

    // The opening can hold its exact strength across many playback ticks.
    if (previous && previous.source === source && samePoint(previous.origin, origin)
      && previous.active.length === active.length && active.every((item, index) => {
        const cached = previous.active[index]!;
        return cached.blast.tick === item.blast.tick && samePoint(cached.blast.position, item.blast.position)
          && cached.strength === item.strength && cached.cover === item.cover
          && cached.exteriorLift === item.exteriorLift && cached.exteriorRim === item.exteriorRim
          && cached.coveredLift === item.coveredLift && cached.coveredRim === item.coveredRim;
      })) return previous.result;

    let result = source;
    for (const item of active) {
      const portal = item.coveredLift > MIN_BYTE_REMOVAL ? this.portal(source, origin, item.blast) : null;
      const attenuated = attenuate(source, origin, item, this.positions, portal);
      if (attenuated !== source) result = result === source ? attenuated : minimumRuns(result, attenuated);
    }
    if (result === source) return source;
    const stable = previous && sameRuns(previous.result, result) ? previous.result : this.intern(result);
    this.remember(key, { active, source, origin, smokeStartTick, blasts, tick, tickRate, result: stable });
    return stable;
  }

  /** Retain equal output identities so rewinding can reuse their shadow projections. */
  private intern(runs: SmokeVoxelRuns): SmokeVoxelRuns {
    if (runs.length > MAX_RECENT_RUNS) return runs;
    let key = 0x811c9dc5;
    for (const [start, length, density] of runs) {
      key = Math.imul(key ^ start, 0x01000193);
      key = Math.imul(key ^ length, 0x01000193);
      key = Math.imul(key ^ density, 0x01000193);
    }
    const previous = this.recent.get(key);
    if (previous !== undefined) {
      if (sameRuns(previous, runs)) return previous;
      this.recentRunCount -= previous.length;
      this.recent.delete(key);
    }
    while (this.recent.size >= MAX_RECENT_SHAPES || this.recentRunCount + runs.length > MAX_RECENT_RUNS) {
      const [oldestKey, oldest] = this.recent.entries().next().value!;
      this.recentRunCount -= oldest.length;
      this.recent.delete(oldestKey);
    }
    this.recent.set(key, runs);
    this.recentRunCount += runs.length;
    return runs;
  }

  private remember(id: string, entry: CachedBlast): void {
    const old = this.latest.get(id);
    if (old) {
      this.runCount -= old.result.length;
      this.latest.delete(id);
    }
    while (this.latest.size >= MAX_CACHED_CLOUDS || this.runCount + entry.result.length > MAX_CACHED_RUNS) {
      const [key, oldest] = this.latest.entries().next().value!;
      this.runCount -= oldest.result.length;
      this.latest.delete(key);
    }
    this.latest.set(id, entry);
    this.runCount += entry.result.length;
  }
}
