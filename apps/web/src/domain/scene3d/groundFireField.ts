import {
  BackSide, Box3, BoxGeometry, GLSL3, Matrix4, Mesh, RawShaderMaterial,
  Vector3, Vector4, type DepthTexture, type Texture,
} from 'three';

import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { INFERNO_VERTEX, INFERNO_FRAGMENT, INFERNO_MAX_SITES } from './groundFireShader';
import { sourcePoint } from './sceneMath';

/** Bounds the projected pass. The fragment shader evaluates the opaque receiver. */
export class GroundFireField {
  private readonly sites = Array.from({ length: INFERNO_MAX_SITES }, () => new Vector4());
  private readonly bounds = new Box3();
  private readonly point = new Vector3();
  private readonly uniforms = {
    sceneDepth: { value: null as DepthTexture | null },
    noiseVolume: { value: null as Texture | null },
    inverseViewProjection: { value: new Matrix4() },
    sites: { value: this.sites },
    siteCount: { value: 0 },
    fireAge: { value: 0 },
    tint: { value: new Vector3() },
    strength: { value: 0 },
  };
  readonly mesh = new Mesh(new BoxGeometry(), new RawShaderMaterial({
    glslVersion: GLSL3, uniforms: this.uniforms, vertexShader: INFERNO_VERTEX, fragmentShader: INFERNO_FRAGMENT,
    side: BackSide, transparent: true, depthWrite: false, depthTest: false, toneMapped: false,
  }));

  constructor() {
    this.mesh.renderOrder = -0.5;
    this.mesh.onBeforeRender = (_renderer, _scene, camera) => {
      this.uniforms.inverseViewProjection.value.multiplyMatrices(camera.matrixWorld, camera.projectionMatrixInverse);
    };
  }

  update(record: ReplayProjectileRecord, tick: number, tickRate: number, births: ReadonlyMap<string, number>,
    noise: Texture): void {
    const age = (tick - record.start_tick) / tickRate;
    this.uniforms.fireAge.value = age;
    this.bounds.makeEmpty();
    let count = 0;
    let spread = 0;
    for (const point of record.flames) {
      const birth = ((births.get(point.join(',')) ?? record.start_tick) - record.start_tick) / tickRate;
      if (birth > age) continue;
      this.point.fromArray(sourcePoint(point));
      this.sites[count++]!.set(this.point.x, this.point.y, this.point.z, birth);
      this.bounds.expandByPoint(this.point);
      spread = Math.max(spread, age - birth);
      if (count === INFERNO_MAX_SITES) break;
    }
    this.uniforms.siteCount.value = count;
    if (count === 0 || age >= 20) {
      this.mesh.visible = false;
      return;
    }
    this.uniforms.noiseVolume.value = noise;
    // Game-side tint is external to the permutation. Use the replay's two fire palettes.
    this.uniforms.tint.value.set(0.08, record.kind === 'incendiary' ? 0.012 : 0.026, 0.004);
    this.uniforms.strength.value = 1;
    const radius = 100 + spread;
    this.point.set(radius, radius * 0.5, radius);
    this.bounds.min.sub(this.point);
    this.bounds.max.add(this.point);
    this.bounds.getCenter(this.mesh.position);
    this.bounds.getSize(this.mesh.scale);
    this.mesh.visible = this.uniforms.sceneDepth.value !== null;
  }

  get needsDepth(): boolean { return this.uniforms.siteCount.value > 0 && this.uniforms.fireAge.value < 20; }

  setDepth(depth: DepthTexture | null): void {
    this.uniforms.sceneDepth.value = depth;
    this.mesh.visible = depth !== null && this.needsDepth;
  }

  dispose(): void {
    this.mesh.removeFromParent();
    this.mesh.geometry.dispose();
    this.mesh.material.dispose();
  }
}
