import { Box3, type Data3DTexture, type Frustum, Vector3, Vector4 } from 'three';

import { SMOKE_OPTICAL_GAIN } from './smokeField';
import { SMOKE_CELL, SMOKE_EDGE } from './smokeGrid';
import type { SmokeVolume } from './smokeVolume';

// Four other samplers hold the native sprite sheets and opaque scene depth.
// Stay inside WebGL2's guaranteed sixteen fragment texture units.
const MAX_SMOKE = 8;
const span = SMOKE_CELL * SMOKE_EDGE;

/** The bloom-only target excludes transparent scene objects. Sample the same changing
 * voxel textures as the visible smoke, including the holes cut by HE explosions. */
export class FireBloomSmoke {
  readonly uniforms = {
    bloomSmokeCount: { value: 0 },
    bloomSmokeGrid: { value: Array<Data3DTexture | null>(MAX_SMOKE).fill(null) },
    bloomSmokeFieldMix: { value: new Float32Array(MAX_SMOKE) },
    bloomSmokeOrigin: { value: Array.from({ length: MAX_SMOKE }, () => new Vector4()) },
    bloomSmokeMin: { value: Array.from({ length: MAX_SMOKE }, () => new Vector3()) },
    bloomSmokeMax: { value: Array.from({ length: MAX_SMOKE }, () => new Vector3()) },
  };
  private readonly bounds = new Box3();

  /** Use conservative bounds for smoke events that carry no density recording.
   * If all samplers are occupied, skip this pass instead of leaking through smoke. */
  prepare(volumes: Iterable<SmokeVolume>, puffBounds: Iterable<Box3>, view: Frustum): boolean {
    const { bloomSmokeCount, bloomSmokeGrid, bloomSmokeOrigin, bloomSmokeMin, bloomSmokeMax } = this.uniforms;
    let count = 0;
    bloomSmokeGrid.value.fill(null);
    for (const volume of volumes) {
      if (!volume.object.visible || !view.intersectsBox(volume.depthBounds(this.bounds))) continue;
      if (count === MAX_SMOKE) return false;
      bloomSmokeGrid.value[count] = volume.densityTexture;
      this.uniforms.bloomSmokeFieldMix.value[count] = volume.fieldMix;
      bloomSmokeOrigin.value[count]!.fromArray(volume.object.matrixWorld.elements, 12);
      bloomSmokeOrigin.value[count]!.w = volume.opacity;
      bloomSmokeMin.value[count]!.copy(this.bounds.min);
      bloomSmokeMax.value[count]!.copy(this.bounds.max);
      count++;
    }
    for (const bounds of puffBounds) {
      if (!view.intersectsBox(bounds)) continue;
      if (count === MAX_SMOKE) return false;
      bloomSmokeOrigin.value[count]!.w = -1;
      bloomSmokeMin.value[count]!.copy(bounds.min);
      bloomSmokeMax.value[count]!.copy(bounds.max);
      count++;
    }
    bloomSmokeCount.value = count;
    return true;
  }
}

export const FIRE_BLOOM_SMOKE = `
precision highp sampler3D;
uniform int bloomSmokeCount;
uniform sampler3D bloomSmokeGrid[${MAX_SMOKE}];
uniform float bloomSmokeFieldMix[${MAX_SMOKE}];
uniform vec4 bloomSmokeOrigin[${MAX_SMOKE}];
uniform vec3 bloomSmokeMin[${MAX_SMOKE}];
uniform vec3 bloomSmokeMax[${MAX_SMOKE}];
varying vec3 vBloomPosition;

float fireTransmission(sampler3D grid, float phase, vec4 origin, vec3 lo, vec3 hi, vec3 ray, vec3 inverse, float reach) {
  vec3 a = (lo - cameraPosition) * inverse;
  vec3 b = (hi - cameraPosition) * inverse;
  vec3 enter = min(a, b), leave = max(a, b);
  float first = max(0., max(enter.x, max(enter.y, enter.z)));
  float last = min(reach, min(leave.x, min(leave.y, leave.z)));
  if (last <= first) return 1.;
  if (origin.w < 0.) return 0.;
  float steps = ceil((last - first) / ${(SMOKE_CELL / 2).toFixed(1)});
  float stepLength = (last - first) / steps;
  float opticalDepth = 0.;
  for (int i = 0; i < ${Math.ceil(Math.sqrt(3) * span / (SMOKE_CELL / 2)) + 2}; i++) {
    if (float(i) >= steps) break;
    vec3 p = cameraPosition - origin.xyz + (first + (float(i) + 0.5) * stepLength) * ray;
    vec4 history = texture(grid, vec3(p.x, -p.z, p.y) / ${span.toFixed(1)} + 0.5);
    float core = mix(history.b, history.a, phase), expanded = mix(history.r, history.g, phase);
    float contact = smoothstep(10., 40., last - first - (float(i) + 0.5) * stepLength);
    float density = min(1., mix(core, max(core, expanded), contact) * ${SMOKE_OPTICAL_GAIN.toFixed(2)});
    opticalDepth += density * stepLength * 0.22 * origin.w * origin.w;
    if (opticalDepth >= 8.) return 0.;
  }
  return exp2(-opticalDepth);
}

float fireBloomTransmission() {
  if (bloomSmokeCount == 0) return 1.;
  vec3 offset = vBloomPosition - cameraPosition;
  float reach = length(offset);
  vec3 ray = offset / max(reach, 1e-6);
  vec3 inverse = mix(vec3(-1.), vec3(1.), step(vec3(0.), ray)) / max(abs(ray), vec3(1e-8));
  float pass = 1.;
  // WebGL requires literal sampler-array indices.
  ${Array.from({ length: MAX_SMOKE }, (_, i) =>
    `if (bloomSmokeCount > ${i} && pass > 0.) pass *= fireTransmission(bloomSmokeGrid[${i}], bloomSmokeFieldMix[${i}], bloomSmokeOrigin[${i}], bloomSmokeMin[${i}], bloomSmokeMax[${i}], ray, inverse, reach);`).join('\n  ')}
  return pass;
}
`;
