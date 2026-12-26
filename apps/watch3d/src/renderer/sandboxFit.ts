import { MathUtils, Vector3 } from 'three';
import type { Viewport } from './overheadFit';

/** Fit an oblique view of the Y-up diorama inside the persistent controls. */
export function sandboxFit({ width, height, top, bottom, right }: Viewport, size: Vector3, fov: number, cut = false) {
  const phi = MathUtils.degToRad(cut ? 52 : 41);
  const yaw = cut ? 0.035 : 0.1;
  const back = new Vector3().setFromSphericalCoords(1, phi, yaw);
  const across = new Vector3(Math.cos(yaw), 0, -Math.sin(yaw));
  const up = new Vector3().crossVectors(back, across);

  // Slopes of the four usable screen edges relative to the optical axis.
  const focal = height / (2 * Math.tan(MathUtils.degToRad(fov / 2)));
  const leftSlope = (width / 2 - 8) / focal;
  const rightSlope = Math.max(1, width - right - 16) / focal - leftSlope;
  const topSlope = (height / 2 - top) / focal;
  const bottomSlope = Math.max(1, height - top - bottom) / focal - topSlope;

  // At camera depth d each point must satisfy e.g.
  // x - cameraX <= rightSlope * (d - z). Keep the tightest bound per edge.
  let l = -Infinity, r = -Infinity, t = -Infinity, b = -Infinity;
  const point = new Vector3();
  for (const x of [-size.x / 2, size.x / 2]) {
    for (const z of [-size.z / 2, size.z / 2]) {
      // Tall landmarks sit within the footprint. Leave the upper quarter
      // off the empty corner columns and let the plinth extend under the dock.
      for (const y of cut ? [0, size.y] : [size.y * 0.1, size.y * 0.75]) {
        point.set(x, y, z);
        const u = point.dot(across), v = point.dot(up), depth = point.dot(back);
        l = Math.max(l, -u + leftSlope * depth);
        r = Math.max(r, u + rightSlope * depth);
        t = Math.max(t, v + topSlope * depth);
        b = Math.max(b, -v + bottomSlope * depth);
      }
    }
  }
  const d = Math.max((l + r) / (leftSlope + rightSlope), (t + b) / (topSlope + bottomSlope));
  const target = new Vector3()
    .addScaledVector(across, (r - l + (leftSlope - rightSlope) * d) / 2)
    .addScaledVector(up, (t - b + (bottomSlope - topSlope) * d) / 2)
    .addScaledVector(back, d);
  // Keep the orbit pivot near the playing surface when the user starts to pan.
  const radius = (target.y - size.y * 0.25) / back.y;
  target.addScaledVector(back, -radius);
  return { target, radius, phi, yaw };
}
