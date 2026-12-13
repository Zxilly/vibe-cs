import { Box3, Matrix4, Vector3 } from 'three';
import type { Vec3 } from '../types/sandbox';

export const MAP_WIDTH = 22.0;
export const TABLE_WIDTH = 23.0;

// crates/renderer/src/camera.rs: (x, y, z) -> (x, z, -y).
const sourceBasis = new Matrix4().set(
  1, 0, 0, 0,
  0, 0, 1, 0,
  0, -1, 0, 0,
  0, 0, 0, 1,
);

export function sourceDirection([x, y, z]: number[], out = new Vector3()) {
  return out.set(x, z, -y).normalize();
}

/** Bounds are in the GLB's native space, including its scene node transforms. */
export class MapTransform {
  readonly scale: number;
  readonly mapMatrix: Matrix4;
  private readonly sourceMatrix: Matrix4;
  private readonly inverseSourceMatrix: Matrix4;

  constructor(readonly bounds: Box3, sourceZUp: boolean, unitsPerSourceUnit = 1) {
    const box = sourceZUp ? bounds.clone().applyMatrix4(sourceBasis) : bounds;
    const size = box.getSize(new Vector3());
    const center = box.getCenter(new Vector3());
    const fit = MAP_WIDTH / Math.max(size.x, size.z);
    if (!Number.isFinite(fit) || fit <= 0) throw new Error('Invalid map footprint');

    // Anchor the lowest surface to the glass, not the vertical midpoint.
    const normalization = new Matrix4().makeScale(fit, fit, fit)
      .setPosition(-center.x * fit, -box.min.y * fit, -center.z * fit);
    this.mapMatrix = sourceZUp ? normalization.clone().multiply(sourceBasis) : normalization;
    this.scale = fit * unitsPerSourceUnit;
    this.sourceMatrix = normalization.clone().multiply(sourceBasis)
      .scale(new Vector3().setScalar(unitsPerSourceUnit));
    this.inverseSourceMatrix = this.sourceMatrix.clone().invert();
  }

  source2ToSandbox({ x, y, z }: Vec3, out = new Vector3()): Vector3 {
    return out.set(x, y, z).applyMatrix4(this.sourceMatrix);
  }

  sandboxToSource2(pos: Vector3, out = new Vector3()): Vector3 {
    return out.copy(pos).applyMatrix4(this.inverseSourceMatrix);
  }
}
