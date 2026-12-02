import { BufferAttribute, BufferGeometry, Frustum, Matrix4, PerspectiveCamera, SkinnedMesh, Sphere, Vector3, Vector4 } from 'three';
import { describe, expect, it } from 'vitest';

import { skinBounds, updateSkinSphere } from './skinBounds';

describe('dynamic skin bounds', () => {
  it('encloses transformed vertices with mixed, zero and unnormalized byte weights', () => {
    const model = {
      positions: new Float32Array([4, -1, 2, -5, 2, 0, 10, -2, -4, 8, 3, -5]),
      joints: new Uint8Array([0, 1, 2, 2, 0, 1, 2, 2, 2, 2, 2, 2, 1, 0, 2, 2]),
      weights: new Uint8Array([255, 255, 0, 0, 35, 200, 0, 0, 0, 0, 0, 0, 250, 0, 0, 0]),
    };
    const transforms = [
      new Matrix4().set(1, 0.5, -0.5, 30, 0, 2, 0.3, 3, 0, 0, 1, 10, 0, 0, 0, 1),
      new Matrix4().set(-1, 1.5, 0.5, 20, 1, 0, 2, 8, 0, 0, 1, 22, 0, 0, 0, 1),
      new Matrix4().makeTranslation(30_000, 30_000, 30_000),
    ];
    const matrices = Float32Array.from(transforms.flatMap(matrix => matrix.elements));
    const sphere = new Sphere();
    const bounds = skinBounds(model);
    expect(bounds.support).toHaveLength(2);
    expect(updateSkinSphere(sphere, bounds, matrices)).toBe(true);
    for (let vertex = 0; vertex < model.positions.length / 3; vertex += 1) {
      const [x, y, z] = model.positions.subarray(vertex * 3, vertex * 3 + 3);
      const point = new Vector3();
      for (let slot = vertex * 4; slot < vertex * 4 + 4; slot += 1) {
        const matrix = new Matrix4().fromArray(matrices, model.joints[slot]! * 16);
        const posed = new Vector4(x, y, z, 1).applyMatrix4(matrix);
        point.addScaledVector(new Vector3(posed.x, posed.y, posed.z), model.weights[slot]! / 255);
      }
      expect(sphere.containsPoint(point)).toBe(true);
    }
    expect(sphere.radius).toBeLessThan(100);
  });

  it('changes visibility when the actual pose carries a mesh beyond its bind bound', () => {
    const positions = new Float32Array([100, 0, -10, 101, 0, -10, 100, 1, -10]);
    const bounds = skinBounds({
      positions, joints: new Uint8Array(12),
      weights: new Uint8Array([255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]),
    });
    const camera = new PerspectiveCamera(60, 1, 1, 100);
    camera.updateMatrixWorld();
    const frustum = new Frustum().setFromProjectionMatrix(new Matrix4().multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
    const geometry = new BufferGeometry().setAttribute('position', new BufferAttribute(positions, 3));
    const mesh = new SkinnedMesh(geometry);
    mesh.boundingSphere = new Sphere();
    expect(updateSkinSphere(mesh.boundingSphere, bounds, Float32Array.from(new Matrix4().elements))).toBe(true);
    expect(frustum.intersectsObject(mesh)).toBe(false);
    expect(updateSkinSphere(mesh.boundingSphere, bounds, Float32Array.from(new Matrix4().makeTranslation(-100, 0, 0).elements))).toBe(true);
    expect(frustum.intersectsObject(mesh)).toBe(true);
    geometry.dispose();
  });
});
