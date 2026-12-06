import type { Point3 } from './sceneMath';

export const SMOKE_GRID_CONFIG = {
  edge: 32,
  cellSize: 20,
  brickEdge: 4,
  maxByteDensity: 255,
  maskWordBits: 32,
  maskWordShift: 5,
  maskBitMask: 31,
  riseCache: {
    maxShapes: 64,
    maxRuns: 32 ** 3,
  },
} as const;

export const SMOKE_EDGE = SMOKE_GRID_CONFIG.edge;
export const SMOKE_CELL = SMOKE_GRID_CONFIG.cellSize;
const BRICK_EDGE = SMOKE_GRID_CONFIG.brickEdge;
export const SMOKE_BRICKS_PER_AXIS = SMOKE_EDGE / BRICK_EDGE;
export const SMOKE_BRICK_MASK_WORDS = SMOKE_BRICKS_PER_AXIS ** 3 / SMOKE_GRID_CONFIG.maskWordBits;

export type SmokeVoxelRuns = readonly (readonly [start: number, length: number, density: number])[];

/** Recorded density of the cell containing a Source position, in [0, 1]. */
export function smokeVoxelDensity(runs: SmokeVoxelRuns, origin: Point3, position: Point3): number {
  const x = Math.floor((position[0] - origin[0]) / SMOKE_CELL + SMOKE_EDGE / 2);
  const y = Math.floor((position[1] - origin[1]) / SMOKE_CELL + SMOKE_EDGE / 2);
  const z = Math.floor((position[2] - origin[2]) / SMOKE_CELL + SMOKE_EDGE / 2);
  if (x < 0 || x >= SMOKE_EDGE || y < 0 || y >= SMOKE_EDGE || z < 0 || z >= SMOKE_EDGE) return 0;
  const index = x + SMOKE_EDGE * (y + SMOKE_EDGE * z);
  let low = 0;
  let high = runs.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    const [start, count, density] = runs[middle]!;
    if (index < start) high = middle;
    else if (index >= start + count) low = middle + 1;
    else return density / SMOKE_GRID_CONFIG.maxByteDensity;
  }
  return 0;
}

/** Apply the same plane densities to the volume and its sunlight projection. */
function weightSmokePlanes(runs: SmokeVoxelRuns, weights: readonly number[]): SmokeVoxelRuns {
  const planeSize = SMOKE_EDGE * SMOKE_EDGE;
  const weighted: [start: number, length: number, density: number][] = [];
  let changed = false;
  for (const [start, length, density] of runs) {
    const end = start + length;
    for (let from = start; from < end;) {
      const plane = Math.floor(from / planeSize);
      const to = Math.min(end, (plane + 1) * planeSize);
      const value = Math.round(density * weights[plane]!);
      changed ||= value !== density;
      if (value > 0) {
        const last = weighted.at(-1);
        if (last && last[0] + last[1] === from && last[2] === value) last[1] += to - from;
        else weighted.push([from, to - from, value]);
      }
      from = to;
    }
  }
  return changed ? weighted : runs;
}

/** Keeps derived shape identities stable when the renderer revisits a growth phase. */
export class SmokeRiseCache {
  private readonly shapes = new WeakMap<SmokeVoxelRuns, Map<readonly number[], SmokeVoxelRuns>>();
  private readonly entries: { source: WeakRef<SmokeVoxelRuns>; weights: readonly number[]; runCount: number }[] = [];
  private runCount = 0;

  runs(source: SmokeVoxelRuns, weights: readonly number[]): SmokeVoxelRuns {
    const cached = this.shapes.get(source)?.get(weights);
    if (cached !== undefined) return cached;

    const runs = weightSmokePlanes(source, weights);
    const runCount = runs === source ? 0 : runs.length;
    while (this.entries.length >= SMOKE_GRID_CONFIG.riseCache.maxShapes
      || this.runCount + runCount > SMOKE_GRID_CONFIG.riseCache.maxRuns) {
      const oldest = this.entries.shift()!;
      const owner = oldest.source.deref();
      if (owner !== undefined) {
        const phases = this.shapes.get(owner)!;
        phases.delete(oldest.weights);
        if (phases.size === 0) this.shapes.delete(owner);
      }
      this.runCount -= oldest.runCount;
    }

    let phases = this.shapes.get(source);
    if (phases === undefined) {
      phases = new Map();
      this.shapes.set(source, phases);
    }
    phases.set(weights, runs);
    this.entries.push({ source: new WeakRef(source), weights, runCount });
    this.runCount += runCount;
    return runs;
  }
}

// Each texel contributes to samples up to half a cell beyond its voxel faces.
const firstBrick = Uint8Array.from({ length: SMOKE_EDGE },
  (_, cell) => Math.max(0, Math.floor((cell - 1) / BRICK_EDGE)));
const lastBrick = Uint8Array.from({ length: SMOKE_EDGE },
  (_, cell) => Math.min(SMOKE_BRICKS_PER_AXIS - 1, Math.floor((cell + 1) / BRICK_EDGE)));

/** A clear bit guarantees zero trilinear density anywhere in the brick. */
export function writeSmokeBrickMask(mask: Uint32Array, runs: SmokeVoxelRuns): void {
  mask.fill(0);
  for (const [start, length] of runs) {
    const end = start + length;
    for (let from = start; from < end;) {
      const row = Math.floor(from / SMOKE_EDGE);
      const to = Math.min(end, (row + 1) * SMOKE_EDGE);
      const x0 = firstBrick[from % SMOKE_EDGE]!;
      const x1 = lastBrick[(to - 1) % SMOKE_EDGE]!;
      const y = row % SMOKE_EDGE;
      const z = Math.floor(row / SMOKE_EDGE);
      const bits = ((1 << (x1 - x0 + 1)) - 1) << x0;
      // Eight adjacent X bricks share a word, so the span needs one write per row.
      for (let bz = firstBrick[z]!; bz <= lastBrick[z]!; bz += 1) {
        for (let by = firstBrick[y]!; by <= lastBrick[y]!; by += 1) {
          const bit = SMOKE_BRICKS_PER_AXIS * (by + SMOKE_BRICKS_PER_AXIS * bz);
          const word = bit >>> SMOKE_GRID_CONFIG.maskWordShift;
          mask[word] = mask[word]! | (bits << (bit & SMOKE_GRID_CONFIG.maskBitMask));
        }
      }
      from = to;
    }
  }
}
