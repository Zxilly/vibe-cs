import { Box3, Vector3, type Sphere } from 'three';

import type { SkinnedModel } from '../../data/playerAssetBinary';

const SKIN_BOUNDS_CONFIG = {
  positionStride: 3,
  influencesPerVertex: 4,
  maxWeightByte: 255,
  matrixStride: 16,
  emptySphereRadius: 0.01,
  float32ErrorMargin: 1e-5,
  sphereRadiusPadding: 0.01,
} as const;

interface JointSupport {
  readonly offset: number;
  readonly centre: Vector3;
  readonly halfSize: Vector3;
  readonly maxCoordinate: number;
}

export interface SkinBounds {
  readonly support: readonly JointSupport[];
  readonly minimumWeight: number;
  readonly maximumWeight: number;
}

/** Model-space vertices affected by each joint. Shared by instances of the same model. */
export function skinBounds({ positions, joints, weights }: Pick<SkinnedModel, 'positions' | 'joints' | 'weights'>): SkinBounds {
  const { positionStride, influencesPerVertex, maxWeightByte, matrixStride } = SKIN_BOUNDS_CONFIG;
  const boxes: (Box3 | undefined)[] = [];
  const point = new Vector3();
  let minimumWeight = maxWeightByte * influencesPerVertex;
  let maximumWeight = 0;
  for (let vertex = 0; vertex < positions.length / positionStride; vertex += 1) {
    point.fromArray(positions, vertex * positionStride);
    let total = 0;
    const firstSlot = vertex * influencesPerVertex;
    for (let slot = firstSlot; slot < firstSlot + influencesPerVertex; slot += 1) {
      const weight = weights[slot]!;
      total += weight;
      if (weight !== 0) (boxes[joints[slot]!] ??= new Box3()).expandByPoint(point);
    }
    minimumWeight = Math.min(minimumWeight, total);
    maximumWeight = Math.max(maximumWeight, total);
  }
  const support: JointSupport[] = [];
  for (const [bone, box] of boxes.entries()) {
    if (box === undefined) continue;
    support.push({
      offset: bone * matrixStride,
      centre: box.getCenter(new Vector3()),
      halfSize: box.getSize(new Vector3()).multiplyScalar(0.5),
      maxCoordinate: Math.max(
        Math.abs(box.min.x), Math.abs(box.min.y), Math.abs(box.min.z),
        Math.abs(box.max.x), Math.abs(box.max.y), Math.abs(box.max.z),
      ),
    });
  }
  return { support, minimumWeight: minimumWeight / maxWeightByte, maximumWeight: maximumWeight / maxWeightByte };
}

/** Updates a detached-bind mesh's local sphere from the same matrices sent to the skinning shader. */
export function updateSkinSphere(sphere: Sphere, { support, minimumWeight, maximumWeight }: SkinBounds, matrices: Float32Array): boolean {
  if (support.length === 0) {
    sphere.center.set(0, 0, 0);
    sphere.radius = SKIN_BOUNDS_CONFIG.emptySphereRadius;
    return true;
  }
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  let magnitude = 0;
  for (const { offset, centre, halfSize, maxCoordinate } of support) {
    const m00 = matrices[offset]!, m01 = matrices[offset + 4]!, m02 = matrices[offset + 8]!, tx = matrices[offset + 12]!;
    const m10 = matrices[offset + 1]!, m11 = matrices[offset + 5]!, m12 = matrices[offset + 9]!, ty = matrices[offset + 13]!;
    const m20 = matrices[offset + 2]!, m21 = matrices[offset + 6]!, m22 = matrices[offset + 10]!, tz = matrices[offset + 14]!;
    const x = m00 * centre.x + m01 * centre.y + m02 * centre.z + tx;
    const y = m10 * centre.x + m11 * centre.y + m12 * centre.z + ty;
    const z = m20 * centre.x + m21 * centre.y + m22 * centre.z + tz;
    const a00 = Math.abs(m00), a01 = Math.abs(m01), a02 = Math.abs(m02);
    const a10 = Math.abs(m10), a11 = Math.abs(m11), a12 = Math.abs(m12);
    const a20 = Math.abs(m20), a21 = Math.abs(m21), a22 = Math.abs(m22);
    const dx = a00 * halfSize.x + a01 * halfSize.y + a02 * halfSize.z;
    const dy = a10 * halfSize.x + a11 * halfSize.y + a12 * halfSize.z;
    const dz = a20 * halfSize.x + a21 * halfSize.y + a22 * halfSize.z;
    minX = Math.min(minX, x - dx); maxX = Math.max(maxX, x + dx);
    minY = Math.min(minY, y - dy); maxY = Math.max(maxY, y + dy);
    minZ = Math.min(minZ, z - dz); maxZ = Math.max(maxZ, z + dz);
    magnitude = Math.max(magnitude,
      (a00 + a01 + a02) * maxCoordinate + Math.abs(tx),
      (a10 + a11 + a12) * maxCoordinate + Math.abs(ty),
      (a20 + a21 + a22) * maxCoordinate + Math.abs(tz));
  }

  // Dividing by the total weight yields a convex combination of joint positions.
  // Restore the actual range of totals, including zero weights at the local origin.
  minX *= minX < 0 ? maximumWeight : minimumWeight;
  minY *= minY < 0 ? maximumWeight : minimumWeight;
  minZ *= minZ < 0 ? maximumWeight : minimumWeight;
  maxX *= maxX > 0 ? maximumWeight : minimumWeight;
  maxY *= maxY > 0 ? maximumWeight : minimumWeight;
  maxZ *= maxZ > 0 ? maximumWeight : minimumWeight;

  // Use the affine term size before cancellation to cover float32 shader math.
  const radius = Math.hypot(maxX - minX, maxY - minY, maxZ - minZ) * 0.5
    + magnitude * maximumWeight * SKIN_BOUNDS_CONFIG.float32ErrorMargin
    + SKIN_BOUNDS_CONFIG.sphereRadiusPadding;
  if (!Number.isFinite(radius)) return false;
  sphere.center.set((minX + maxX) * 0.5, (minY + maxY) * 0.5, (minZ + maxZ) * 0.5);
  sphere.radius = radius;
  return true;
}
