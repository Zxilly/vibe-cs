import type { Point3 } from './sceneMath';
import { flameSeed } from './utilityParticles';

interface OutlineAnchor {
  readonly position: Point3;
  readonly seed: number;
  /** Outward direction in the horizontal Source plane. */
  readonly heading: number;
}

const GROUND_FIRE_OUTLINE_CONFIG = {
  footprintRadius: 30,
  floorTolerance: 1,
  sectors: 6,
  anchorLiftZ: 1.5,
} as const;

const FOOTPRINT_DIAMETER_SQUARED = (2 * GROUND_FIRE_OUTLINE_CONFIG.footprintRadius) ** 2;
const ALL_SECTORS = (1 << GROUND_FIRE_OUTLINE_CONFIG.sectors) - 1;
const directions = Array.from({ length: GROUND_FIRE_OUTLINE_CONFIG.sectors }, (_, i) => {
  const heading = i * (2 * Math.PI / GROUND_FIRE_OUTLINE_CONFIG.sectors);
  return {
    heading,
    dx: GROUND_FIRE_OUTLINE_CONFIG.footprintRadius * Math.cos(heading),
    dy: GROUND_FIRE_OUTLINE_CONFIG.footprintRadius * Math.sin(heading),
    bit: 1 << i,
    opposite: 1 << ((i + GROUND_FIRE_OUTLINE_CONFIG.sectors / 2) % GROUND_FIRE_OUTLINE_CONFIG.sectors),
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
      if (Math.abs(nz - z) > GROUND_FIRE_OUTLINE_CONFIG.floorTolerance) continue;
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
      for (let axis = 0; axis < GROUND_FIRE_OUTLINE_CONFIG.sectors / 2; axis++) {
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
      const position: Point3 = [x + dx, y + dy, z + GROUND_FIRE_OUTLINE_CONFIG.anchorLiftZ];
      outline.push({ position, heading, seed: flameSeed(position) });
    }
  }
  layouts.set(flames, outline);
  return outline;
}
