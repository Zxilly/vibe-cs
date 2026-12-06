import { Box3, Data3DTexture, LinearFilter, RGBAFormat, UnsignedByteType, Vector3, Vector4, type Frustum } from 'three';
import {
  Break,
  Fn,
  If,
  Loop,
  abs,
  cameraPosition,
  ceil,
  exp2,
  float,
  int,
  length,
  max,
  min,
  mix,
  smoothstep,
  step,
  texture3D,
  uniform,
  uniformArray,
  vec3,
} from 'three/tsl';
import type { Node } from 'three/webgpu';

import { SMOKE_OPTICAL_GAIN } from './smokeField';
import { SMOKE_CELL, SMOKE_EDGE } from './smokeGrid';
import type { SmokeVolume } from './smokeVolume';

const FIRE_BLOOM_SMOKE_CONFIG = {
  maxSmokeSlots: 8,
  span: SMOKE_CELL * SMOKE_EDGE,
  stepSize: SMOKE_CELL / 2,
  maxSteps: Math.ceil(Math.sqrt(3) * (SMOKE_CELL * SMOKE_EDGE) / (SMOKE_CELL / 2)) + 2,
  emptyVolumeChannels: 4,
  matrixTranslationOffset: 12,
  opaqueBoxSentinel: -1,
  reachEpsilon: 1e-6,
  rayEpsilon: 1e-8,
  contactRange: [10.0, 40.0] as const,
  extinctionPerUnit: 0.22,
  opaqueOpticalDepth: 8.0,
} as const;

const { maxSmokeSlots: MAX_SMOKE, span: SPAN, stepSize: STEP_SIZE, maxSteps: MAX_STEPS } = FIRE_BLOOM_SMOKE_CONFIG;

function createEmptyVolume(): Data3DTexture {
  const tex = new Data3DTexture(new Uint8Array(FIRE_BLOOM_SMOKE_CONFIG.emptyVolumeChannels), 1, 1, 1);
  tex.format = RGBAFormat;
  tex.type = UnsignedByteType;
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.needsUpdate = true;
  return tex;
}

/** The bloom-only target excludes transparent scene objects. Sample the same changing
 * voxel textures as the visible smoke, including the holes cut by HE explosions. */
export class FireBloomSmoke {
  private readonly emptyVolume = createEmptyVolume();
  private readonly fieldMixArray = Array<number>(MAX_SMOKE).fill(0);
  private readonly originArray = Array.from({ length: MAX_SMOKE }, () => new Vector4());
  private readonly minArray = Array.from({ length: MAX_SMOKE }, () => new Vector3());
  private readonly maxArray = Array.from({ length: MAX_SMOKE }, () => new Vector3());

  readonly uniforms = {
    bloomSmokeCount: uniform(0, 'int'),
    bloomSmokeGrid: Array.from({ length: MAX_SMOKE }, () => texture3D(this.emptyVolume)),
    bloomSmokeFieldMix: uniformArray<'float'>(this.fieldMixArray, 'float'),
    bloomSmokeOrigin: uniformArray<'vec4'>(this.originArray, 'vec4'),
    bloomSmokeMin: uniformArray<'vec3'>(this.minArray, 'vec3'),
    bloomSmokeMax: uniformArray<'vec3'>(this.maxArray, 'vec3'),
  };

  private readonly bounds = new Box3();

  /** Use conservative bounds for smoke events that carry no density recording.
   * If all samplers are occupied, skip this pass instead of leaking through smoke. */
  prepare(volumes: Iterable<SmokeVolume>, puffBounds: Iterable<Box3>, view: Frustum): boolean {
    const { bloomSmokeCount, bloomSmokeGrid } = this.uniforms;
    let count = 0;
    for (const node of bloomSmokeGrid) node.value = this.emptyVolume;
    for (const volume of volumes) {
      if (!volume.object.visible || !view.intersectsBox(volume.depthBounds(this.bounds))) continue;
      if (count === MAX_SMOKE) return false;
      bloomSmokeGrid[count]!.value = volume.densityTexture;
      this.fieldMixArray[count] = volume.fieldMix;
      this.originArray[count]!.fromArray(volume.object.matrixWorld.elements, FIRE_BLOOM_SMOKE_CONFIG.matrixTranslationOffset);
      this.originArray[count]!.w = volume.opacity;
      this.minArray[count]!.copy(this.bounds.min);
      this.maxArray[count]!.copy(this.bounds.max);
      count++;
    }
    for (const bounds of puffBounds) {
      if (!view.intersectsBox(bounds)) continue;
      if (count === MAX_SMOKE) return false;
      this.originArray[count]!.w = FIRE_BLOOM_SMOKE_CONFIG.opaqueBoxSentinel;
      this.minArray[count]!.copy(bounds.min);
      this.maxArray[count]!.copy(bounds.max);
      count++;
    }
    bloomSmokeCount.value = count;
    return true;
  }

  dispose(): void {
    for (const node of this.uniforms.bloomSmokeGrid) node.value = this.emptyVolume;
    this.emptyVolume.dispose();
  }
}

export type FireBloomSmokeUniforms = FireBloomSmoke['uniforms'];

/**
 * Computes volumetric smoke transmittance between the camera and a world-space
 * fire/HE bloom fragment so isolated bloom never leaks through smoke clouds.
 */
export function tslFireBloomTransmission(
  worldPosNode: Node<'vec3'>,
  uniforms: FireBloomSmokeUniforms,
): Node<'float'> {
  return Fn(() => {
    const pass = float(1.0).toVar();
    If(uniforms.bloomSmokeCount.greaterThan(int(0)), () => {
      const cfg = FIRE_BLOOM_SMOKE_CONFIG;
      const offset = worldPosNode.sub(cameraPosition);
      const reach = length(offset);
      const ray = offset.div(max(reach, float(cfg.reachEpsilon)));
      const inverse = mix(vec3(-1.0), vec3(1.0), step(vec3(0.0), ray)).div(max(abs(ray), vec3(cfg.rayEpsilon)));

      for (let slot = 0; slot < MAX_SMOKE; slot++) {
        If(uniforms.bloomSmokeCount.greaterThan(int(slot)).and(pass.greaterThan(0.0)), () => {
          const lo = uniforms.bloomSmokeMin.element(int(slot));
          const hi = uniforms.bloomSmokeMax.element(int(slot));
          const origin = uniforms.bloomSmokeOrigin.element(int(slot));
          const phase = uniforms.bloomSmokeFieldMix.element(int(slot));
          const a = lo.sub(cameraPosition).mul(inverse);
          const b = hi.sub(cameraPosition).mul(inverse);
          const enter = min(a, b);
          const leave = max(a, b);
          const first = max(float(0.0), max(enter.x, max(enter.y, enter.z)));
          const last = min(reach, min(leave.x, min(leave.y, leave.z)));
          If(last.greaterThan(first), () => {
            If(origin.w.lessThan(0.0), () => {
              pass.assign(0.0);
            }).Else(() => {
              const steps = ceil(last.sub(first).div(STEP_SIZE));
              const stepLength = last.sub(first).div(steps);
              const opticalDepth = float(0.0).toVar();
              const blocked = float(0.0).equal(1.0).toVar();
              Loop({ start: int(0), end: int(MAX_STEPS), type: 'int', condition: '<' }, ({ i }) => {
                const fi = i.toFloat();
                If(fi.greaterThanEqual(steps), () => { Break(); });
                const dist = first.add(fi.add(0.5).mul(stepLength));
                const p = cameraPosition.sub(origin.xyz).add(ray.mul(dist));
                const uvw = vec3(p.x, p.z.negate(), p.y).div(SPAN).add(0.5);
                const history = uniforms.bloomSmokeGrid[slot]!.sample(uvw).level(float(0));
                const core = mix(history.z, history.w, phase);
                const expanded = mix(history.x, history.y, phase);
                const contact = smoothstep(cfg.contactRange[0], cfg.contactRange[1], last.sub(first).sub(fi.add(0.5).mul(stepLength)));
                const density = min(float(1.0), mix(core, max(core, expanded), contact).mul(SMOKE_OPTICAL_GAIN));
                opticalDepth.addAssign(density.mul(stepLength).mul(cfg.extinctionPerUnit).mul(origin.w).mul(origin.w));
                If(opticalDepth.greaterThanEqual(cfg.opaqueOpticalDepth), () => {
                  blocked.assign(true);
                  Break();
                });
              });
              If(blocked, () => {
                pass.assign(0.0);
              }).Else(() => {
                pass.mulAssign(exp2(opticalDepth.negate()));
              });
            });
          });
        });
      }
    });
    return pass;
  })();
}
