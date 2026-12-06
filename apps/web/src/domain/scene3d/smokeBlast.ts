import type { MapScene } from '../../data/mapSceneBinary';
import { roofClearance } from './mapRoof';
import { SMOKE_CELL, SMOKE_EDGE, type SmokeVoxelRuns } from './smokeGrid';
import type { Point3 } from './sceneMath';

const SMOKE_BLAST_TIMING = {
  durationSeconds: 3.85,
  lightDurationSeconds: 5.6,
  minSmokeAgeSeconds: 0.4,
  directLightEndSeconds: 4.45,
  openingStartSeconds: 0.082,
  openingEndSeconds: 0.145,
  openAirRefillStartSeconds: 2.65,
  apertureRimEndSeconds: 3.55,
  coveredRefillStartSeconds: 1.05,
  coveredRefillEndSeconds: 1.94,
  light: {
    minAgeSeconds: 0.02,
    directRampEndSeconds: 0.09,
    directTailStartSeconds: 3.15,
    interiorRampStartSeconds: 0.075,
    interiorRampEndSeconds: 0.15,
    interiorTailStartSeconds: 2.8,
    interiorTailEndSeconds: 3.95,
    ambientTailStartSeconds: 5.0,
    exteriorRampStartSeconds: 0.065,
    exteriorRampEndSeconds: 0.145,
    exteriorDipStartSeconds: 1.95,
    exteriorDipEndSeconds: 2.85,
    exteriorBumpStartSeconds: 3.15,
    exteriorBumpEndSeconds: 3.9,
    upperBandStartSeconds: 0.075,
    upperBandDurationSeconds: 0.175,
  },
  aperture: {
    earlyDropStartSeconds: 0.35,
    earlyDropEndSeconds: 0.75,
    heightRiseStartSeconds: 0.16,
    heightRiseEndSeconds: 0.85,
    heightFallStartSeconds: 0.12,
    heightFallEndSeconds: 0.96,
    exteriorRimStartSeconds: 0.62,
    exteriorRimPeakSeconds: 1.95,
    exteriorRimTailStartSeconds: 3,
    coveredLiftStartSeconds: 0.22,
    coveredLiftPeakSeconds: 0.50,
    coveredLiftTailStartSeconds: 1,
    coveredLiftEndSeconds: 1.3,
    coveredRimStartSeconds: 1.05,
    coveredRimPeakSeconds: 2.3,
    coveredRimTailStartSeconds: 2.7,
  },
} as const;

const SMOKE_BLAST_GEOMETRY = {
  openAirRadius: 179,
  coveredRadius: 265,
  roofClearanceMin: 150,
  roofReach: 280,
  radialFeather: 60,
  heightFeather: 23,
  heightRise: 22,
  sideReach: 250,
  coveredApertureReach: 285,
  minByteRemoval: 0.5 / 255,
  occupiedReach: Math.sqrt(3) * SMOKE_CELL * SMOKE_EDGE / 2,
  baseHeight: 24,
  baseHeightCoverDrop: 3,
  mainFloorMargin: 10,
  portalLowestZ: -174,
  rimLowestZ: 6,
  corridorZMin: -50,
  corridorZMax: 100,
  corridorAnisotropyThreshold: 0.10,
  edgeLiftBand: [50, 95] as const,
  lowPortalBand: [79, 110] as const,
  exteriorRimBand: [66, 104] as const,
  coveredSideBand: [49, 66] as const,
  edgePerturbAmplitude: 10,
  edgeFreqSinX: 0.043,
  edgeFreqSinY: 0.022,
  edgeFreqCosY: 0.037,
  edgeFreqCosX: 0.024,
  edgeFreqCosZ: 0.028,
  portalMiddleZ: [-16, 7] as const,
  portalAxialSlope: 0.55,
  portalAcrossBand: [47, 85] as const,
  portalReachStart: 215,
  exteriorRimHorizontal: [105, 155] as const,
  exteriorRimDistanceStart: 195,
  exteriorRimSideZ: [18, 42] as const,
  coveredSideUpstreamDot: [0.76, 0.95] as const,
  coveredSideHorizontal: [64, 95] as const,
  coveredSideDistance: [155, 205] as const,
  coveredSideZ: [16, 32] as const,
} as const;

const SMOKE_BLAST_STRENGTH = {
  directPeak: 0.95,
  interiorAmbientPeak: 0.57,
  exteriorBase: 0.38,
  exteriorDip: 0.29,
  exteriorBump: 0.07,
  coveredCoreReduction: 0.02,
  earlyDropHeight: 50,
  exteriorLiftCeiling: 18,
  exteriorLiftDrop: 15,
  exteriorLiftQuantizeStep: 3,
  exteriorRimPeak: 0.96,
  coveredLiftPeak: 0.98,
  coveredRimPeak: 0.60,
} as const;

const SMOKE_BLAST_CACHE = {
  maxCachedClouds: 16,
  maxCachedRuns: SMOKE_EDGE ** 3,
  maxRecentShapes: 64,
  maxRecentRuns: 16_384,
  fnv1aOffsetBasis: 0x811c9dc5,
  fnv1aPrime: 0x01000193,
} as const;

export const SMOKE_BLAST_SECONDS = SMOKE_BLAST_TIMING.durationSeconds;
export const SMOKE_BLAST_LIGHT_SECONDS = SMOKE_BLAST_TIMING.lightDurationSeconds;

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
      if (z < SMOKE_BLAST_GEOMETRY.corridorZMin || z > SMOKE_BLAST_GEOMETRY.corridorZMax) continue;
      const x = offsetX + SMOKE_CELL * (index % SMOKE_EDGE);
      const y = offsetY + SMOKE_CELL * (row % SMOKE_EDGE);
      if (x * x + y * y > SMOKE_BLAST_GEOMETRY.sideReach * SMOKE_BLAST_GEOMETRY.sideReach) continue;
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
  if (Math.hypot(xx - yy, 2 * xy) <= SMOKE_BLAST_GEOMETRY.corridorAnisotropyThreshold * (xx + yy)) return null;
  const angle = Math.atan2(2 * xy, xx - yy) * 0.5;
  const x = Math.cos(angle), y = Math.sin(angle);
  return x * sumX + y * sumY < 0 ? [-x, -y] : [x, y];
}

function attenuate(
  runs: SmokeVoxelRuns, origin: Point3, shape: ActiveBlast, positions: Float64Array, portal: HorizontalAxis | null,
): SmokeVoxelRuns {
  const g = SMOKE_BLAST_GEOMETRY;
  const { blast: { position: blast }, strength, cover, exteriorLift, exteriorRim, coveredLift, coveredRim } = shape;
  const reach = g.openAirRadius + (g.coveredRadius - g.openAirRadius) * cover;
  const baseHeight = g.baseHeight - g.baseHeightCoverDrop * cover;
  const reachSquared = reach * reach;
  const rimActive = exteriorRim + coveredRim > g.minByteRemoval;
  const maxReach = portal !== null ? g.coveredApertureReach : rimActive ? Math.max(reach, g.sideReach) : reach;
  const maxReachSquared = maxReach * maxReach;
  const mainFloor = baseHeight + Math.min(0, exteriorLift) - g.mainFloorMargin;
  const lowest = portal !== null ? g.portalLowestZ : rimActive ? Math.min(mainFloor, g.rimLowestZ) : mainFloor;
  const ux = origin[0] - blast[0];
  const uy = origin[1] - blast[1];
  const axisLength = Math.hypot(ux, uy);
  const coveredSide = axisLength > 0 && coveredRim > g.minByteRemoval;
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
  const featherStart = reach - g.radialFeather;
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
        const edgeLift = exteriorLift * (1 - smoothstep(g.edgeLiftBand[0], g.edgeLiftBand[1], dz));
        const lowBand = portal !== null ? 1 - smoothstep(g.lowPortalBand[0], g.lowPortalBand[1], dz) : 0;
        const rimBand = exteriorRim > g.minByteRemoval ? 1 - smoothstep(g.exteriorRimBand[0], g.exteriorRimBand[1], dz) : 0;
        const sideBand = coveredSide ? 1 - smoothstep(g.coveredSideBand[0], g.coveredSideBand[1], dz) : 0;
        append(weighted, index, from - index, density);
        for (let point = from; point < to; point += 1) {
          const dx = positions[point - base]!;
          const distanceSquared = dx * dx + rowSquared;
          let value = density;
          if (distanceSquared < maxReachSquared) {
            const horizontalSquared = dx * dx + dySquared;
            const horizontal = rimBand > 0 || sideBand > 0 ? Math.sqrt(horizontalSquared) : 0;
            const height = baseHeight + g.heightRise * horizontalSquared / reachSquared + edgeLift;
            const edge = g.edgePerturbAmplitude
              * Math.sin(dx * g.edgeFreqSinX + dy * g.edgeFreqSinY)
              * Math.cos(dy * g.edgeFreqCosY - dx * g.edgeFreqCosX + dz * g.edgeFreqCosZ);
            const distance = Math.sqrt(distanceSquared);
            const above = smoothstep(height, height + g.heightFeather, dz + edge);
            const inside = 1 - smoothstep(featherStart, reach, distance);
            let removal = strength * inside * above;
            if (portal !== null && lowBand > 0) {
              const axial = dx * portal[0] + dy * portal[1];
              const across = Math.abs(dx * portal[1] - dy * portal[0]);
              const middle = smoothstep(g.portalMiddleZ[0], g.portalMiddleZ[1], dz + g.portalAxialSlope * axial)
                * (1 - smoothstep(g.portalAcrossBand[0], g.portalAcrossBand[1], across));
              const reachFactor = 1 - smoothstep(g.portalReachStart, g.coveredApertureReach, distance);
              removal = Math.max(removal, coveredLift * reachFactor * middle * lowBand);
            }
            if (rimBand > 0) {
              const rim = smoothstep(g.exteriorRimHorizontal[0], g.exteriorRimHorizontal[1], horizontal)
                * (1 - smoothstep(g.exteriorRimDistanceStart, g.sideReach, distance));
              const side = smoothstep(g.exteriorRimSideZ[0], g.exteriorRimSideZ[1], dz + edge) * rimBand;
              removal = Math.max(removal, rim * side * exteriorRim);
            }
            if (sideBand > 0 && horizontal > 0) {
              const upstream = smoothstep(
                g.coveredSideUpstreamDot[0],
                g.coveredSideUpstreamDot[1],
                -(dx * ux + dy * uy) / (axisLength * horizontal),
              );
              const rim = smoothstep(g.coveredSideHorizontal[0], g.coveredSideHorizontal[1], horizontal)
                * (1 - smoothstep(g.coveredSideDistance[0], g.coveredSideDistance[1], distance));
              const side = smoothstep(g.coveredSideZ[0], g.coveredSideZ[1], dz + edge) * sideBand;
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
    const t = SMOKE_BLAST_TIMING;
    const lt = t.light;
    const s = SMOKE_BLAST_STRENGTH;
    let result: SmokeBlastLight | null = null;
    let strongest = 0;
    for (const blast of blasts) {
      const age = (tick - blast.tick) / tickRate;
      if (age <= lt.minAgeSeconds || age >= SMOKE_BLAST_LIGHT_SECONDS || blast.tick - smokeStartTick < t.minSmokeAgeSeconds * tickRate) continue;
      const [x, y, z] = blast.position;
      if (Math.hypot(origin[0] - x, origin[1] - y, origin[2] - z) > SMOKE_BLAST_GEOMETRY.sideReach + SMOKE_BLAST_GEOMETRY.occupiedReach) continue;
      const cover = this.roofCover(blast);
      const exposed = 1 - cover;
      const directTail = 1 - smoothstep(lt.directTailStartSeconds, t.directLightEndSeconds, age);
      const direct = s.directPeak * exposed * smoothstep(lt.minAgeSeconds, lt.directRampEndSeconds, age) * directTail;
      // The covered cavity returns to its unperturbed probe light before the exterior tail.
      const interior = s.interiorAmbientPeak
        * smoothstep(lt.interiorRampStartSeconds, lt.interiorRampEndSeconds, age)
        * (1 - smoothstep(lt.interiorTailStartSeconds, lt.interiorTailEndSeconds, age));
      const ambientTail = 1 - smoothstep(lt.ambientTailStartSeconds, SMOKE_BLAST_LIGHT_SECONDS, age);
      const exterior = smoothstep(lt.exteriorRampStartSeconds, lt.exteriorRampEndSeconds, age) * ambientTail
        * (s.exteriorBase - s.exteriorDip * smoothstep(lt.exteriorDipStartSeconds, lt.exteriorDipEndSeconds, age)
          + s.exteriorBump * smoothstep(lt.exteriorBumpStartSeconds, lt.exteriorBumpEndSeconds, age));
      const ambient = cover * interior + exposed * exterior;
      const strength = Math.max(direct, ambient);
      if (strength > strongest) {
        // The initial disturbance reaches higher into the exposed plume.
        const upperBand = exposed * (1 - Math.min(1, Math.max(0, (age - lt.upperBandStartSeconds) / lt.upperBandDurationSeconds)));
        result = { position: blast.position, direct, ambient, cover, upperBand };
        strongest = strength;
      }
    }
    return result;
  }

  private roofCover(blast: SmokeBlast): number {
    let cover = this.cover.get(blast);
    if (cover === undefined) {
      const { roofClearanceMin, roofReach } = SMOKE_BLAST_GEOMETRY;
      const clearance = this.map === null ? roofReach : roofClearance(this.map, blast.position, roofReach);
      cover = 1 - smoothstep(roofClearanceMin, roofReach, clearance);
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
    const t = SMOKE_BLAST_TIMING;
    const at = t.aperture;
    const g = SMOKE_BLAST_GEOMETRY;
    const s = SMOKE_BLAST_STRENGTH;
    // Byte-valued aperture geometry follows the replay's server tick. The journal's
    // endpoint blend and the optical envelope still follow the fractional playhead.
    const phaseTick = Math.floor(tick);
    for (const blast of blasts) {
      const age = (phaseTick - blast.tick) / tickRate;
      if (age <= t.openingStartSeconds || age >= SMOKE_BLAST_SECONDS || blast.tick - smokeStartTick < t.minSmokeAgeSeconds * tickRate) continue;
      const [x, y, z] = blast.position;
      const [ox, oy, oz] = origin;
      if (Math.hypot(ox - x, oy - y, oz - z) > g.coveredApertureReach + g.occupiedReach) continue;
      const cover = this.roofCover(blast);
      const refillStart = t.openAirRefillStartSeconds + (t.coveredRefillStartSeconds - t.openAirRefillStartSeconds) * cover;
      const refillEnd = SMOKE_BLAST_SECONDS + (t.coveredRefillEndSeconds - SMOKE_BLAST_SECONDS) * cover;
      // A fully open exterior core has no residual cells to shade along the ray.
      const strength = (1 - s.coveredCoreReduction * cover)
        * smoothstep(t.openingStartSeconds, t.openingEndSeconds, age)
        * (1 - smoothstep(refillStart, refillEnd, age));
      const openAir = 1 - cover;
      // The exterior aperture first drops into the lower layer, then rejoins the
      // sustained opening while the outer rim catches up.
      const earlyDrop = s.earlyDropHeight * (1 - smoothstep(at.earlyDropStartSeconds, at.earlyDropEndSeconds, age));
      const height = s.exteriorLiftCeiling * (1 - smoothstep(at.heightRiseStartSeconds, at.heightRiseEndSeconds, age))
        - s.exteriorLiftDrop * smoothstep(at.heightFallStartSeconds, at.heightFallEndSeconds, age)
        - earlyDrop;
      // Three-unit bands preserve both authored endpoints and keep adjacent
      // server ticks from uploading slightly different byte grids and shadows.
      const exteriorLift = openAir
        * (s.exteriorLiftCeiling - s.exteriorLiftQuantizeStep * Math.round((s.exteriorLiftCeiling - height) / s.exteriorLiftQuantizeStep));
      const exteriorRim = s.exteriorRimPeak * openAir
        * smoothstep(at.exteriorRimStartSeconds, at.exteriorRimPeakSeconds, age)
        * (1 - smoothstep(at.exteriorRimTailStartSeconds, t.apertureRimEndSeconds, age));
      const coveredLift = s.coveredLiftPeak * cover
        * smoothstep(at.coveredLiftStartSeconds, at.coveredLiftPeakSeconds, age)
        * (1 - smoothstep(at.coveredLiftTailStartSeconds, at.coveredLiftEndSeconds, age));
      const coveredRim = s.coveredRimPeak * cover
        * smoothstep(at.coveredRimStartSeconds, at.coveredRimPeakSeconds, age)
        * (1 - smoothstep(at.coveredRimTailStartSeconds, t.apertureRimEndSeconds, age));
      if (Math.max(strength, exteriorRim, coveredRim) <= g.minByteRemoval) continue;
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
      const portal = item.coveredLift > g.minByteRemoval ? this.portal(source, origin, item.blast) : null;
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
    const { maxRecentRuns, maxRecentShapes, fnv1aOffsetBasis, fnv1aPrime } = SMOKE_BLAST_CACHE;
    if (runs.length > maxRecentRuns) return runs;
    let key: number = fnv1aOffsetBasis;
    for (const [start, length, density] of runs) {
      key = Math.imul(key ^ start, fnv1aPrime);
      key = Math.imul(key ^ length, fnv1aPrime);
      key = Math.imul(key ^ density, fnv1aPrime);
    }
    const previous = this.recent.get(key);
    if (previous !== undefined) {
      if (sameRuns(previous, runs)) return previous;
      this.recentRunCount -= previous.length;
      this.recent.delete(key);
    }
    while (this.recent.size >= maxRecentShapes || this.recentRunCount + runs.length > maxRecentRuns) {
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
    while (this.latest.size >= SMOKE_BLAST_CACHE.maxCachedClouds || this.runCount + entry.result.length > SMOKE_BLAST_CACHE.maxCachedRuns) {
      const [key, oldest] = this.latest.entries().next().value!;
      this.runCount -= oldest.result.length;
      this.latest.delete(key);
    }
    this.latest.set(id, entry);
    this.runCount += entry.result.length;
  }
}
