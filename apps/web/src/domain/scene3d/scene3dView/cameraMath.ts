import type { CameraPoseDiagnostic, CameraSample } from '../../../shared/desktop/dto';
import type { NativeCameraSample } from '../nativeScene3d';
import type { Scene3DMode } from '../types';

export const SCENE3D_MODES = {
  free: 'free',
  follow: 'follow',
  camera: 'camera',
} as const satisfies Record<Scene3DMode, Scene3DMode>;

export function isScene3DMode(value: string): value is Scene3DMode {
  return value === SCENE3D_MODES.free || value === SCENE3D_MODES.follow || value === SCENE3D_MODES.camera;
}

export function lerpAngleDeg(a: number, b: number, alpha: number): number {
  let delta = ((b - a + 540) % 360) - 180;
  if (delta < -180) delta += 360;
  return a + delta * alpha;
}

type Vec3Tuple = readonly [number, number, number];

function segVel(a: Vec3Tuple, b: Vec3Tuple, dt: number): Vec3Tuple | null {
  if (dt <= 1e-4 || dt > 1.0) return null;
  const dx = b[0] - a[0], dy = b[1] - a[1], dz = b[2] - a[2];
  return Math.hypot(dx, dy, dz) <= 512 ? [dx / dt, dy / dt, dz / dt] : null;
}

/** Centered two-segment velocity avoids piecewise jumps across 8-tick demo samples. */
export function centeredVelocity(
  pos: Vec3Tuple,
  prevPos: Vec3Tuple | null,
  nextPos: Vec3Tuple | null,
  prevDt: number,
  nextDt: number,
): Vec3Tuple {
  const v0 = prevPos !== null ? segVel(prevPos, pos, prevDt) : null;
  const v1 = nextPos !== null ? segVel(pos, nextPos, nextDt) : null;
  if (v0 !== null && v1 !== null) {
    return [0.5 * (v0[0] + v1[0]), 0.5 * (v0[1] + v1[1]), 0.5 * (v0[2] + v1[2])];
  }
  return v1 ?? v0 ?? [0, 0, 0];
}

export function slerpQuaternion(
  a: readonly [number, number, number, number],
  b: readonly [number, number, number, number],
  alpha: number,
): [number, number, number, number] {
  let bx = b[0];
  let by = b[1];
  let bz = b[2];
  let bw = b[3];
  let dot = a[0] * bx + a[1] * by + a[2] * bz + a[3] * bw;
  if (dot < 0) {
    dot = -dot;
    bx = -bx;
    by = -by;
    bz = -bz;
    bw = -bw;
  }
  let x: number;
  let y: number;
  let z: number;
  let w: number;
  if (dot > 0.9995) {
    x = a[0] + (bx - a[0]) * alpha;
    y = a[1] + (by - a[1]) * alpha;
    z = a[2] + (bz - a[2]) * alpha;
    w = a[3] + (bw - a[3]) * alpha;
  } else {
    const theta0 = Math.acos(Math.min(1, Math.max(-1, dot)));
    const sinTheta0 = Math.sin(theta0);
    const theta = theta0 * alpha;
    const sinTheta = Math.sin(theta);
    const s0 = Math.cos(theta) - (dot * sinTheta) / sinTheta0;
    const s1 = sinTheta / sinTheta0;
    x = a[0] * s0 + bx * s1;
    y = a[1] * s0 + by * s1;
    z = a[2] * s0 + bz * s1;
    w = a[3] * s0 + bw * s1;
  }
  const len = Math.hypot(x, y, z, w) || 1;
  return [x / len, y / len, z / len, w / len];
}

export function quaternionToSourceYawPitch(
  q: readonly [number, number, number, number],
): { yaw: number; pitch: number } {
  const [x, y, z, w] = q;
  // Forward vector (+X in Source) rotated by unit quaternion q.
  const fx = 1 - 2 * (y * y + z * z);
  const fy = 2 * (x * y + w * z);
  const fz = 2 * (x * z - w * y);
  const yaw = (Math.atan2(fy, fx) * 180) / Math.PI;
  const pitch = (-Math.asin(Math.max(-1, Math.min(1, fz))) * 180) / Math.PI;
  return { yaw, pitch };
}

export function cameraPoseHasIssue(pose: CameraPoseDiagnostic | undefined): boolean {
  return (
    pose !== undefined
    && (pose.insideSolid
      || pose.nearWall
      || pose.crossedSurface
      || pose.headOccluded === true
      || pose.chestOccluded === true
      || pose.targetInView === false)
  );
}

export function buildCameraPathSamples(
  samples: readonly CameraSample[] | null,
  diagnostics: readonly CameraPoseDiagnostic[] | null,
): readonly NativeCameraSample[] {
  if (samples === null || samples.length === 0) return [];
  return samples.map((s, index) => {
    const { yaw, pitch } = quaternionToSourceYawPitch(s.quaternion);
    return {
      tick: s.tick,
      position: [s.position.x, s.position.y, s.position.z],
      quaternion: [s.quaternion[0], s.quaternion[1], s.quaternion[2], s.quaternion[3]],
      yaw,
      pitch,
      fov: s.fov,
      hasIssue: cameraPoseHasIssue(diagnostics?.[index]),
    };
  });
}

export function sampleCameraAtTick(
  samples: readonly CameraSample[] | null,
  diagnostics: readonly CameraPoseDiagnostic[] | null,
  tick: number,
): NativeCameraSample | null {
  if (samples === null || samples.length === 0) return null;
  if (tick <= samples[0]!.tick) {
    const s = samples[0]!;
    const { yaw, pitch } = quaternionToSourceYawPitch(s.quaternion);
    return {
      tick: s.tick,
      position: [s.position.x, s.position.y, s.position.z],
      quaternion: [s.quaternion[0], s.quaternion[1], s.quaternion[2], s.quaternion[3]],
      yaw,
      pitch,
      fov: s.fov,
      hasIssue: cameraPoseHasIssue(diagnostics?.[0]),
    };
  }
  const lastIdx = samples.length - 1;
  const last = samples[lastIdx]!;
  if (tick >= last.tick) {
    const { yaw, pitch } = quaternionToSourceYawPitch(last.quaternion);
    return {
      tick: last.tick,
      position: [last.position.x, last.position.y, last.position.z],
      quaternion: [last.quaternion[0], last.quaternion[1], last.quaternion[2], last.quaternion[3]],
      yaw,
      pitch,
      fov: last.fov,
      hasIssue: cameraPoseHasIssue(diagnostics?.[lastIdx]),
    };
  }
  let lo = 0;
  let hi = lastIdx;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (samples[mid]!.tick <= tick) lo = mid;
    else hi = mid;
  }
  const a = samples[lo]!;
  const b = samples[hi]!;
  const span = Math.max(1e-6, b.tick - a.tick);
  const alpha = Math.max(0, Math.min(1, (tick - a.tick) / span));
  const quat = slerpQuaternion(a.quaternion, b.quaternion, alpha);
  const { yaw, pitch } = quaternionToSourceYawPitch(quat);
  const nearestIdx = alpha < 0.5 ? lo : hi;
  return {
    tick,
    position: [
      a.position.x + (b.position.x - a.position.x) * alpha,
      a.position.y + (b.position.y - a.position.y) * alpha,
      a.position.z + (b.position.z - a.position.z) * alpha,
    ],
    quaternion: quat,
    yaw,
    pitch,
    fov: a.fov + (b.fov - a.fov) * alpha,
    hasIssue: cameraPoseHasIssue(diagnostics?.[nearestIdx]),
  };
}
