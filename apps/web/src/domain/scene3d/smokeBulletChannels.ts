import { Vector3, Vector4 } from 'three';

import type { ReplayBulletTrace } from '../../shared/desktop/dto';

// The installed smoke-volume shader reserves 16 finite segments, with a
// radial factor of 0.05 and a 100-unit taper as a segment reaches its impact.
export const SMOKE_BULLET_CONFIG = {
  limit: 16,
  radius: 20,
  lifetimeSeconds: 1,
  recordStartColumn: 16,
  impactTaperScale: 0.01,
  shiftDistance: 20,
  rayEpsilon: 1e-8,
  rayMaskRadiusBiasSq: 1,
} as const;

export const SMOKE_BULLET_LIMIT = SMOKE_BULLET_CONFIG.limit;
export const SMOKE_BULLET_SECONDS = SMOKE_BULLET_CONFIG.lifetimeSeconds;
const AXES = ['x', 'y', 'z'] as const;

/** Slab clip in volume-local Three coordinates, including the channel's width. */
function intersectsSmoke(start: Vector3, delta: Vector3, low: Vector3, high: Vector3): boolean {
  let enter = 0, leave = 1;
  for (const axis of AXES) {
    const min = low[axis] - SMOKE_BULLET_CONFIG.radius, max = high[axis] + SMOKE_BULLET_CONFIG.radius;
    if (delta[axis] === 0) {
      if (start[axis] < min || start[axis] > max) return false;
    } else {
      const a = (min - start[axis]) / delta[axis], b = (max - start[axis]) / delta[axis];
      enter = Math.max(enter, Math.min(a, b));
      leave = Math.min(leave, Math.max(a, b));
      if (leave < enter) return false;
    }
  }
  return true;
}

export class SmokeBulletChannels {
  readonly uniforms = {
    smokeBulletCount: { value: 0 },
    smokeBulletStarts: { value: Array.from({ length: SMOKE_BULLET_CONFIG.limit }, () => new Vector4()) },
    smokeBulletDeltas: { value: Array.from({ length: SMOKE_BULLET_CONFIG.limit }, () => new Vector4()) },
  };
  private readonly start = new Vector3();
  private readonly delta = new Vector3();

  set(traces: readonly ReplayBulletTrace[], tick: number, tickRate: number, born: number,
    centre: Vector3, low: Vector3, high: Vector3): void {
    let count = 0;
    // The journal is chronological. Keep the newest intersecting shots when the
    // shader's list fills, so older healing channels yield to fresh impacts.
    for (let i = traces.length - 1; i >= 0 && count < SMOKE_BULLET_CONFIG.limit; --i) {
      const { tick: shot, start, end } = traces[i]!;
      const age = (tick - shot) / tickRate;
      if (shot < born || age >= SMOKE_BULLET_SECONDS) break;
      if (age < 0) continue;
      this.start.set(start[0], start[2], -start[1]).sub(centre);
      this.delta.set(end[0] - start[0], end[2] - start[2], start[1] - end[1]);
      if (!intersectsSmoke(this.start, this.delta, low, high)) continue;
      this.uniforms.smokeBulletStarts.value[count]!.set(
        this.start.x, this.start.y, this.start.z, age / SMOKE_BULLET_SECONDS);
      this.uniforms.smokeBulletDeltas.value[count]!.set(
        this.delta.x, this.delta.y, this.delta.z, 1 / this.delta.lengthSq());
      count++;
    }
    this.uniforms.smokeBulletCount.value = count;
  }
}

export const SMOKE_BULLET_SHADER = `
// Project each finite segment onto the plane normal to the camera ray. A
// segment farther than its radius from that ray cannot affect any march step.
uint smokeBulletRayMask(vec3 origin, vec3 ray, int id, int count) {
  uint mask = 0u;
  for (int i = 0; i < count; i++) {
    vec3 a = smokeRecord(id, ${SMOKE_BULLET_CONFIG.recordStartColumn} + i).xyz - origin, b = smokeRecord(id, ${SMOKE_BULLET_CONFIG.recordStartColumn} + ${SMOKE_BULLET_CONFIG.limit} + i).xyz;
    vec3 start = a - ray * dot(a, ray), delta = b - ray * dot(b, ray);
    float t = clamp(-dot(start, delta) / max(dot(delta, delta), ${SMOKE_BULLET_CONFIG.rayEpsilon}), 0., 1.);
    vec3 offset = start + t * delta;
    if (dot(offset, offset) <= ${(SMOKE_BULLET_CONFIG.radius ** 2 + SMOKE_BULLET_CONFIG.rayMaskRadiusBiasSq).toFixed(1)}) mask |= 1u << uint(i);
  }
  return mask;
}

vec4 smokeBulletInfluence(vec3 p, uint mask, int id, int count) {
  float hole = 0.;
  vec3 axis = vec3(0.);
  for (int i = 0; i < count; i++) {
    if ((mask & (1u << uint(i))) == 0u) continue;
    vec4 start = smokeRecord(id, ${SMOKE_BULLET_CONFIG.recordStartColumn} + i), dir = smokeRecord(id, ${SMOKE_BULLET_CONFIG.recordStartColumn} + ${SMOKE_BULLET_CONFIG.limit} + i);
    vec3 fromStart = p - start.xyz;
    vec3 radial = fromStart - dir.xyz * clamp(dot(fromStart, dir.xyz) * dir.w, 0., 1.);
    float r2 = dot(radial, radial);
    if (r2 < ${(SMOKE_BULLET_CONFIG.radius ** 2).toFixed(1)}) {
      float atImpact = 1. - clamp(length(fromStart - dir.xyz) * ${SMOKE_BULLET_CONFIG.impactTaperScale}, 0., 1.);
      float fill = start.w + sqrt(r2) / ${SMOKE_BULLET_CONFIG.radius.toFixed(1)} + atImpact;
      hole = max(hole, 1. - smoothstep(0., 1., fill));
      axis = mix(axis, -dir.xyz * sqrt(dir.w), hole);
    }
  }
  vec3 shift = dot(axis, axis) > 0. ? normalize(axis) * (${SMOKE_BULLET_CONFIG.shiftDistance.toFixed(1)} * hole * hole * hole) : vec3(0.);
  return vec4(shift, hole);
}
`;
