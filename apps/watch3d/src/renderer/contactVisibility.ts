import type { Node, PerspectiveCamera, TextureNode } from 'three/webgpu';
import {
  Fn, If, clamp, cross, dFdx, dFdy, dot, float, getViewPosition, ivec2, max, min, normalize,
  screenCoordinate, screenSize, screenUV, select, textureLoad, uniform, vec2,
} from 'three/tsl';

// Fixed inner and outer taps keep the VPOST estimate stable without a noise
// texture, blur targets or history that would bleed across floor changes.
const offsets = [
  [0.3, 0], [-0.3, 0], [0, 0.3], [0, -0.3],
  [0.5, 0.5], [-0.5, 0.5], [0.5, -0.5], [-0.5, -0.5],
];

/** Estimate local contact from the scene pass, before the spectator halo. */
export function contactVisibility(depth: TextureNode, camera: PerspectiveCamera, scale: Node<'float'>): Node<'float'> {
  const inverse = uniform(camera.projectionMatrixInverse);
  const focal = 0.5 / Math.tan(camera.fov * Math.PI / 360);
  return Fn(() => {
    const raw = textureLoad(depth, ivec2(screenCoordinate)).r;
    const center = getViewPosition(screenUV, raw, inverse).toVar();
    // Evaluate derivatives outside divergent control flow. Orient toward
    // the viewer on both WebGPU and WebGL, whose Y derivatives differ.
    const n = normalize(cross(dFdy(center), dFdx(center)));
    const normal = select(dot(n, center).greaterThan(0), n.negate(), n).toVar();
    // post_gpu/sao.rs uses a 30 Source unit radius and 0.5 unit bias.
    const radius = scale.mul(30);
    const extent = min(radius.mul(screenSize.y).mul(focal).div(center.z.negate()), 16);
    const visibility = float(1).toVar();
    If(raw.lessThan(1).and(extent.greaterThan(1.5)), () => {
      const sum = float(0).toVar();
      for (const [x, y] of offsets) {
        const pixel = clamp(screenCoordinate.add(vec2(x, y).mul(extent)), vec2(0), screenSize.sub(1)).floor();
        const sample = textureLoad(depth, ivec2(pixel)).r;
        const position = getViewPosition(pixel.add(0.5).div(screenSize), sample, inverse);
        const delta = position.sub(center).div(radius).toVar();
        const weight = max(float(1).sub(dot(delta, delta)), 0);
        sum.addAssign(weight.mul(max(dot(delta, normal).sub(0.5 / 30), 0)));
      }
      // Native applies SAO to indirect lighting. The composite already
      // contains direct sun, so bound the attenuation of the combined HDR.
      visibility.subAssign(min(sum.mul(2 * 1.3 / offsets.length), 0.28));
    });
    return visibility;
  })();
}
