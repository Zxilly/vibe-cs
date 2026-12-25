import { DirectionalLight, TSL, Vector3, type Node } from 'three/webgpu';
import { min, shadow } from 'three/tsl';
import type { Operator } from './Operator';
import { ACTOR_SHADOW_LAYER, MAP_SHADOW_LAYER } from './quality.ts';

// @types/three doesn't specialize ShadowNode's output. With transmitted
// shadows disabled both passes return scalar visibility.
function visibility(light: DirectionalLight) {
  return shadow(light) as unknown as Node<'float'>;
}

// The second light supplies only a projection matrix. It is never added to
// the scene. Occlusion by either caster set removes the same direct sun.
export class ActorShadows {
  readonly sun = new DirectionalLight();
  private readonly mapNode;
  private readonly actorNode;
  private readonly point = new Vector3();
  private count = 0;

  constructor(key: DirectionalLight) {
    const { sun } = this;
    sun.name = 'Players';
    sun.castShadow = true;
    sun.shadow.autoUpdate = false;
    // The renderer uses a linear comparison sampler for PCF. A single
    // bilinear compare suffices for the small, tightly cropped caster map.
    Object.assign(sun.shadow, { filterNode: TSL.BasicShadowFilter });
    sun.shadow.camera.layers.set(ACTOR_SHADOW_LAYER);
    key.shadow.camera.layers.set(MAP_SHADOW_LAYER);
    this.mapNode = visibility(key);
    this.actorNode = visibility(sun);
    Object.assign(key.shadow, { shadowNode: min(this.mapNode, this.actorNode) });
  }

  sync(key: DirectionalLight, actors: readonly Operator[], count: number, scale: number, changed: boolean) {
    const { sun, point } = this;
    const { shadow } = sun;
    const { camera } = shadow;
    const size = Math.min(2048, key.shadow.mapSize.x / 2);
    if (count === this.count && !changed && sun.position.equals(key.position) && shadow.mapSize.x === size) return;
    this.count = count;
    shadow.mapSize.setScalar(size);
    shadow.needsUpdate = true;
    sun.position.copy(key.position);
    sun.updateMatrixWorld();
    camera.near = key.shadow.camera.near;
    camera.far = key.shadow.camera.far;
    shadow.updateMatrices(sun);
    if (!count) return; // Render the empty layer once to clear stale silhouettes.

    // Bounds perpendicular to sunlight cover casters AND their projections,
    // including shadows received on other elevations. Leave room for rifles.
    let x0 = Infinity, x1 = -Infinity, y0 = Infinity, y1 = -Infinity;
    for (let i = 0; i < count; i++) {
      point.copy(actors[i].position).applyMatrix4(camera.matrixWorldInverse);
      x0 = Math.min(x0, point.x);
      x1 = Math.max(x1, point.x);
      y0 = Math.min(y0, point.y);
      y1 = Math.max(y1, point.y);
    }
    // Quantize extents and snap the origin to the texel grid so a moving
    // player doesn't continuously resample all the stationary silhouettes.
    const span = (extent: number) => Math.max(3, Math.ceil(extent + 2 * 128 * scale));
    const width = span(x1 - x0), height = span(y1 - y0);
    const snap = (v: number, length: number) => Math.round(v * size / length) * length / size;
    camera.left = snap((x0 + x1 - width) / 2, width);
    camera.right = camera.left + width;
    camera.bottom = snap((y0 + y1 - height) / 2, height);
    camera.top = camera.bottom + height;
    camera.updateProjectionMatrix();
    const texel = Math.max(width, height) / size;
    shadow.normalBias = Math.min(texel, 2 * scale);
    shadow.bias = -0.5 * shadow.normalBias / (camera.far - camera.near);
  }

  dispose() {
    this.mapNode.dispose();
    this.actorNode.dispose();
  }
}
