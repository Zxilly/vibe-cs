import {
  Box3,
  BoxGeometry,
  Data3DTexture,
  DataTexture,
  FloatType,
  LinearFilter,
  Matrix4,
  Mesh,
  NearestFilter,
  RedFormat,
  RGFormat,
  UnsignedByteType,
  Vector3,
  Vector4,
  type DepthTexture,
  type Texture,
} from 'three';
import { texture, texture3D, uniform, uniformArray } from 'three/tsl';
import type { NodeMaterial } from 'three/webgpu';

import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { createInfernoFieldMaterial, INFERNO_MAX_SITES, type InfernoFieldUniforms } from './groundFireShader';
import { sourcePoint } from './sceneMath';

function createPlaceholderDepth(): DataTexture {
  const tex = new DataTexture(new Float32Array([1]), 1, 1, RedFormat, FloatType);
  tex.minFilter = tex.magFilter = NearestFilter;
  tex.needsUpdate = true;
  return tex;
}

function createPlaceholderNoise(): Data3DTexture {
  const tex = new Data3DTexture(new Uint8Array([19, 38]), 1, 1, 1);
  tex.format = RGFormat;
  tex.type = UnsignedByteType;
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.needsUpdate = true;
  return tex;
}

/** Bounds the projected pass. The fragment shader evaluates the opaque receiver. */
export class GroundFireField {
  private readonly sites = Array.from({ length: INFERNO_MAX_SITES }, () => new Vector4());
  private readonly bounds = new Box3();
  private readonly point = new Vector3();
  private readonly placeholderDepth = createPlaceholderDepth();
  private readonly placeholderNoise = createPlaceholderNoise();
  private depthTexture: DepthTexture | null = null;

  private readonly uniforms: InfernoFieldUniforms = {
    sceneDepth: texture(this.placeholderDepth),
    noiseVolume: texture3D(this.placeholderNoise),
    inverseViewProjection: uniform(new Matrix4()),
    sites: uniformArray(this.sites),
    siteCount: uniform(0),
    fireAge: uniform(0),
    tint: uniform(new Vector3()),
    strength: uniform(0),
  };

  readonly mesh: Mesh<BoxGeometry, NodeMaterial> = new Mesh(
    new BoxGeometry(),
    createInfernoFieldMaterial(this.uniforms),
  );

  constructor() {
    this.mesh.renderOrder = -0.5;
    this.mesh.onBeforeRender = (_renderer, _scene, camera) => {
      this.uniforms.inverseViewProjection.value.multiplyMatrices(camera.matrixWorld, camera.projectionMatrixInverse);
    };
  }

  update(
    record: ReplayProjectileRecord,
    tick: number,
    tickRate: number,
    births: ReadonlyMap<string, number>,
    noise: Texture,
  ): void {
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
    this.mesh.visible = this.depthTexture !== null;
  }

  get needsDepth(): boolean {
    return this.uniforms.siteCount.value > 0 && this.uniforms.fireAge.value < 20;
  }

  setDepth(depth: DepthTexture | null): void {
    this.depthTexture = depth;
    this.uniforms.sceneDepth.value = depth ?? this.placeholderDepth;
    this.mesh.visible = depth !== null && this.needsDepth;
  }

  dispose(): void {
    this.mesh.removeFromParent();
    this.mesh.geometry.dispose();
    this.mesh.material.dispose();
    this.placeholderDepth.dispose();
    this.placeholderNoise.dispose();
  }
}
