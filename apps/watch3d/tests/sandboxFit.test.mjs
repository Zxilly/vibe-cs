import assert from 'node:assert/strict';
import test from 'node:test';
import { PerspectiveCamera, Vector3 } from 'three';
import { sandboxFit } from '../src/renderer/sandboxFit.ts';

// Actual Y-up landmark and perimeter vertices after the playable bounds fit.
const maps = [
  {
    name: 'Nuke',
    size: new Vector3(22, 8.97, 12.5),
    points: [[1.2, 8.97, -3.19], [-10.27, 4.47, 5.91], [10.99, 5, 5.13], [10.88, 3.04, 6.19]],
  },
  {
    name: 'Mirage',
    size: new Vector3(22, 5.84, 19.14),
    points: [[1.13, 4.81, -9.52], [-0.73, 5.84, -5.48], [-10.6, 0.63, 9.08], [9.9, 0.59, 9.49]],
  },
];

test('the cutaway fits the playable surface in a landscape or portrait viewport', () => {
  for (const view of [
    { width: 1118, height: 630, top: 50, bottom: 8, right: 98 },
    { width: 390, height: 844, top: 98, bottom: 190, right: 0 },
  ]) {
    const { width, height, top, right, bottom } = view;
    const camera = new PerspectiveCamera(42, width / height, 0.04, 180);
    const { target, radius, phi, yaw } = sandboxFit(view, new Vector3(20, 2.6, 17), camera.fov, true);
    camera.position.setFromSphericalCoords(radius, phi, yaw).add(target);
    camera.lookAt(target);
    camera.updateMatrixWorld();
    for (const x of [-10, 10]) for (const y of [0, 2.6]) for (const z of [-8.5, 8.5]) {
      const p = new Vector3(x, y, z).project(camera);
      const u = (1 + p.x) * width / 2, v = (1 - p.y) * height / 2;
      assert.ok(u >= 0 && u <= width - right && v >= top - 0.01 && v <= height - bottom + 0.01);
    }
  }
});

for (const { name, size, points } of maps) {
  for (const view of [
    { width: 1280, height: 720, top: 62, bottom: 78, right: name === 'Nuke' ? 90 : 0 },
    { width: 844, height: 390, top: 62, bottom: 118, right: 138 },
    { width: 390, height: 844, top: 118, bottom: 116, right: 0 },
  ]) {
    const { width, height, top, bottom, right } = view;
    test(`sandbox keeps ${name} landmarks clear of controls at ${width}×${height}`, () => {
      const camera = new PerspectiveCamera(42, width / height, 0.04, 180);
      const { target, radius, phi, yaw } = sandboxFit(view, size, camera.fov);
      assert.ok(radius > 0.45 && radius < 140);
      camera.position.setFromSphericalCoords(radius, phi, yaw).add(target);
      camera.lookAt(target);
      camera.updateMatrixWorld();
      const pixels = points.map(point => {
        const ndc = new Vector3(...point).project(camera);
        const x = (1 + ndc.x) * width / 2;
        const y = (1 - ndc.y) * height / 2;
        assert.ok(x > 0 && x < width - right && y > top && y < height - bottom, `${point} at ${x},${y}`);
        return { x, y };
      });
      const xs = pixels.map(p => p.x), ys = pixels.map(p => p.y);
      const usableWidth = width - right;
      const usableHeight = height - top - bottom;
      const fillX = (Math.max(...xs) - Math.min(...xs)) / usableWidth;
      const fillY = (Math.max(...ys) - Math.min(...ys)) / usableHeight;
      assert.ok(Math.max(fillX, fillY) > 0.82);
      assert.ok(Math.abs(Math.min(...xs) + Math.max(...xs) - usableWidth) < usableWidth * 0.07);
    });
  }
}
