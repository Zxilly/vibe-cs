import { Box3, Vector3 } from 'three';

const POSITION_STRIDE = 3;

// The positions are immutable. Geometries clone the shared result before use.
const boundsByPositions = new WeakMap<Uint16Array, Box3>();

export function mapBatchBounds(positions: Uint16Array): Readonly<Box3> {
  const cached = boundsByPositions.get(positions);
  if (cached !== undefined) return cached;

  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  for (let i = 0; i < positions.length; i += POSITION_STRIDE) {
    const x = positions[i]!, y = positions[i + 1]!, z = positions[i + 2]!;
    minX = Math.min(minX, x);
    minY = Math.min(minY, y);
    minZ = Math.min(minZ, z);
    maxX = Math.max(maxX, x);
    maxY = Math.max(maxY, y);
    maxZ = Math.max(maxZ, z);
  }
  const bounds = new Box3(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
  boundsByPositions.set(positions, bounds);
  return bounds;
}
