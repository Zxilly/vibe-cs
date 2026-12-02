export const SMOKE_EDGE = 32;
export const SMOKE_CELL = 20;
const BRICK_EDGE = 4;
export const SMOKE_BRICKS_PER_AXIS = SMOKE_EDGE / BRICK_EDGE;
export const SMOKE_BRICK_MASK_WORDS = SMOKE_BRICKS_PER_AXIS ** 3 / 32;

export type SmokeVoxelRuns = readonly (readonly [start: number, length: number, density: number])[];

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
          const word = bit >>> 5;
          mask[word] = mask[word]! | (bits << (bit & 31));
        }
      }
      from = to;
    }
  }
}
