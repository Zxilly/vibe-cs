import type { Point3 } from './sceneMath';
import { flameSeed } from './utilityParticles';

interface OutlineAnchor {
  readonly position: Point3;
  readonly seed: number;
  /** Outward direction in the horizontal Source plane. */
  readonly heading: number;
}

const FOOTPRINT_RADIUS = 30;
const FOOTPRINT_DIAMETER_SQUARED = (2 * FOOTPRINT_RADIUS) ** 2;
const FLOOR_TOLERANCE = 1;
const SECTORS = 6;
const ALL_SECTORS = (1 << SECTORS) - 1;
const directions = Array.from({ length: SECTORS }, (_, i) => {
  const heading = i * (2 * Math.PI / SECTORS);
  return {
    heading, dx: FOOTPRINT_RADIUS * Math.cos(heading), dy: FOOTPRINT_RADIUS * Math.sin(heading),
    bit: 1 << i, opposite: 1 << ((i + SECTORS / 2) % SECTORS),
  };
});
const layouts = new WeakMap<readonly Point3[], readonly OutlineAnchor[]>();

/** The snapshot used by Source particles is client-side. Reconstruct its exposed
 * perimeter from the overlapping footprints on each recorded burning surface. */
export function groundFireOutline(flames: readonly Point3[]): readonly OutlineAnchor[] {
  const cached = layouts.get(flames);
  if (cached !== undefined) return cached;

  const covered = new Uint8Array(flames.length);
  for (let i = 0; i < flames.length; i++) {
    const [x, y, z] = flames[i]!;
    let mask = covered[i]!;
    for (let j = i + 1; j < flames.length; j++) {
      const [nx, ny, nz] = flames[j]!;
      if (Math.abs(nz - z) > FLOOR_TOLERANCE) continue;
      const dx = nx - x, dy = ny - y;
      const distanceSquared = dx * dx + dy * dy;
      if (distanceSquared > FOOTPRINT_DIAMETER_SQUARED) continue;
      if (distanceSquared === 0) {
        covered[j] = ALL_SECTORS;
        continue;
      }
      // Project onto the three axes shared by opposite samples. A rim point is
      // inside its neighbour if |delta - side|² <= radius².
      let neighbourMask = covered[j]!;
      for (let axis = 0; axis < SECTORS / 2; axis++) {
        const side = directions[axis]!;
        const projection = 2 * (dx * side.dx + dy * side.dy);
        if (projection >= distanceSquared) {
          mask |= side.bit;
          neighbourMask |= side.opposite;
        } else if (-projection >= distanceSquared) {
          mask |= side.opposite;
          neighbourMask |= side.bit;
        }
      }
      covered[j] = neighbourMask;
    }
    covered[i] = mask;
  }

  const outline: OutlineAnchor[] = [];
  for (const [i, [x, y, z]] of flames.entries()) {
    for (const { bit, heading, dx, dy } of directions) {
      if ((covered[i]! & bit) !== 0) continue;
      const position: Point3 = [x + dx, y + dy, z + 1.5];
      outline.push({ position, heading, seed: flameSeed(position) });
    }
  }
  layouts.set(flames, outline);
  return outline;
}
