import type { MapScene } from '../../data/mapSceneBinary';
import { roofClearance } from './mapRoof';
import { SMOKE_CELL, SMOKE_EDGE, type SmokeVoxelRuns } from './smokeGrid';
import type { Point3 } from './sceneMath';

export const SMOKE_BLAST_SECONDS = 3.55;
const MIN_SMOKE_AGE = 0.4;
const OPENING_START = 0.082;
const OPENING_END = 0.145;
const OPEN_AIR_REFILL_START = 2.05;
const COVERED_REFILL_START = 1.05;
const COVERED_REFILL_END = 1.94;
const OPEN_AIR_RADIUS = 179;
const COVERED_RADIUS = 265;
const ROOF_REACH = 280;
const RADIAL_FEATHER = 60;
const HEIGHT_FEATHER = 23;
const HEIGHT_RISE = 22;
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

interface ActiveBlast {
  readonly blast: SmokeBlast;
  readonly strength: number;
  readonly cover: number;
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

function attenuate(
  runs: SmokeVoxelRuns, origin: Point3, blast: Point3, strength: number,
  cover: number, positions: Float64Array,
): SmokeVoxelRuns {
  const reach = OPEN_AIR_RADIUS + (COVERED_RADIUS - OPEN_AIR_RADIUS) * cover;
  const baseHeight = 24 - 3 * cover;
  const reachSquared = reach * reach;
  for (let axis = 0; axis < 3; axis += 1) {
    for (let index = 0; index < SMOKE_EDGE; index += 1) {
      positions[axis * SMOKE_EDGE + index] = origin[axis]!
        + SMOKE_CELL * (index - (SMOKE_EDGE - 1) / 2) - blast[axis]!;
    }
  }
  const [firstX, lastX] = axisBounds(positions, 0, reach);
  const [firstY, lastY] = axisBounds(positions, SMOKE_EDGE, reach);
  const [firstZ, lastZ] = axisBounds(positions, 2 * SMOKE_EDGE, reach);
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
      if (y < firstY || y > lastY || z < firstZ || z > lastZ || dz <= baseHeight - 10) {
        append(weighted, index, rowEnd - index, density);
      } else {
        const base = row * SMOKE_EDGE;
        const from = Math.min(rowEnd, Math.max(index, base + firstX));
        const to = Math.max(from, Math.min(rowEnd, base + lastX + 1));
        const dy = positions[SMOKE_EDGE + y]!;
        const dySquared = dy * dy;
        const rowSquared = dySquared + dz * dz;
        append(weighted, index, from - index, density);
        for (let point = from; point < to; point += 1) {
          const dx = positions[point - base]!;
          const distanceSquared = dx * dx + rowSquared;
          let value = density;
          if (distanceSquared < reachSquared) {
            // Keep the low smoke. The sloping edge and fixed world-space detail let the
            // disturbance feather into the unmodified, collision-shaped density.
            const height = baseHeight + HEIGHT_RISE * (dx * dx + dySquared) / reachSquared;
            const edge = 10 * Math.sin(dx * 0.043 + dy * 0.022) * Math.cos(dy * 0.037 - dx * 0.024 + dz * 0.028);
            const above = smoothstep(height, height + HEIGHT_FEATHER, dz + edge);
            const inside = 1 - smoothstep(featherStart, reach, Math.sqrt(distanceSquared));
            value = Math.round(density * (1 - strength * inside * above));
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
  private readonly cover = new WeakMap<SmokeBlast, number>();
  private readonly recent = new Map<number, SmokeVoxelRuns>();
  private runCount = 0;
  private recentRunCount = 0;

  constructor(private readonly map: MapScene | null = null) {}

  runs(
    id: string, source: SmokeVoxelRuns, origin: Point3, smokeStartTick: number,
    blasts: readonly SmokeBlast[], tick: number, tickRate: number,
  ): SmokeVoxelRuns {
    if (!blasts.length || !source.length) return source;
    const previous = this.latest.get(id);
    if (previous && previous.source === source && previous.tick === tick && previous.tickRate === tickRate
      && previous.smokeStartTick === smokeStartTick && samePoint(previous.origin, origin)
      && previous.blasts.length === blasts.length && blasts.every((blast, index) => {
        const cached = previous.blasts[index]!;
        return blast.tick === cached.tick && samePoint(blast.position, cached.position);
      })) return previous.result;

    const active: ActiveBlast[] = [];
    for (const blast of blasts) {
      const age = (tick - blast.tick) / tickRate;
      if (age <= OPENING_START || age >= SMOKE_BLAST_SECONDS || blast.tick - smokeStartTick < MIN_SMOKE_AGE * tickRate) continue;
      const [x, y, z] = blast.position;
      const [ox, oy, oz] = origin;
      if (Math.hypot(ox - x, oy - y, oz - z) > COVERED_RADIUS + OCCUPIED_REACH) continue;
      let cover = this.cover.get(blast);
      if (cover === undefined) {
        const clearance = this.map === null ? ROOF_REACH : roofClearance(this.map, blast.position, ROOF_REACH);
        cover = 1 - smoothstep(150, ROOF_REACH, clearance);
        this.cover.set(blast, cover);
      }
      const refillStart = OPEN_AIR_REFILL_START + (COVERED_REFILL_START - OPEN_AIR_REFILL_START) * cover;
      const refillEnd = SMOKE_BLAST_SECONDS + (COVERED_REFILL_END - SMOKE_BLAST_SECONDS) * cover;
      const strength = 0.98 * smoothstep(OPENING_START, OPENING_END, age) * (1 - smoothstep(refillStart, refillEnd, age));
      if (strength <= 0.5 / 255) continue;
      active.push({ blast, strength, cover });
    }

    // The opening can hold its exact strength across many playback ticks.
    if (previous && previous.source === source && samePoint(previous.origin, origin)
      && previous.active.length === active.length && active.every((item, index) => {
        const cached = previous.active[index]!;
        return cached.blast === item.blast && cached.strength === item.strength && cached.cover === item.cover;
      })) return previous.result;

    let result = source;
    for (const { blast, strength, cover } of active) {
      const attenuated = attenuate(source, origin, blast.position, strength, cover, this.positions);
      if (attenuated !== source) result = result === source ? attenuated : minimumRuns(result, attenuated);
    }
    if (result === source) return source;
    const stable = previous && sameRuns(previous.result, result) ? previous.result : this.intern(result);
    this.remember(id, { active, source, origin, smokeStartTick, blasts, tick, tickRate, result: stable });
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
