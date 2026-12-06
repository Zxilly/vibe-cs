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

const GROUND_FIRE_FIELD_CONFIG = {
  renderOrder: -0.5,
  maxAgeSeconds: 20,
  baseRadius: 100,
  verticalRadiusScale: 0.5,
  placeholderNoiseRg: [19, 38] as const,
  /** Game-side tint is external to the permutation; use the replay's two fire palettes. */
  tint: {
    incendiary: [0.08, 0.012, 0.004] as const,
    molotov: [0.08, 0.026, 0.004] as const,
  },
} as const;

function createPlaceholderDepth(): DataTexture {
  const tex = new DataTexture(new Float32Array([1]), 1, 1, RedFormat, FloatType);
  tex.minFilter = tex.magFilter = NearestFilter;
  tex.needsUpdate = true;
  return tex;
}

function createPlaceholderNoise(): Data3DTexture {
  const tex = new Data3DTexture(new Uint8Array(GROUND_FIRE_FIELD_CONFIG.placeholderNoiseRg), 1, 1, 1);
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
    sites: uniformArray(this.sites, 'vec4'),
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
    this.mesh.renderOrder = GROUND_FIRE_FIELD_CONFIG.renderOrder;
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
    if (count === 0 || age >= GROUND_FIRE_FIELD_CONFIG.maxAgeSeconds) {
      this.mesh.visible = false;
      return;
    }
    this.uniforms.noiseVolume.value = noise;
    const tint = record.kind === 'incendiary' ? GROUND_FIRE_FIELD_CONFIG.tint.incendiary : GROUND_FIRE_FIELD_CONFIG.tint.molotov;
    this.uniforms.tint.value.set(tint[0], tint[1], tint[2]);
    this.uniforms.strength.value = 1;
    const radius = GROUND_FIRE_FIELD_CONFIG.baseRadius + spread;
    this.point.set(radius, radius * GROUND_FIRE_FIELD_CONFIG.verticalRadiusScale, radius);
    this.bounds.min.sub(this.point);
    this.bounds.max.add(this.point);
    this.bounds.getCenter(this.mesh.position);
    this.bounds.getSize(this.mesh.scale);
    this.mesh.visible = this.depthTexture !== null;
  }

  get needsDepth(): boolean {
    return this.uniforms.siteCount.value > 0 && this.uniforms.fireAge.value < GROUND_FIRE_FIELD_CONFIG.maxAgeSeconds;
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
