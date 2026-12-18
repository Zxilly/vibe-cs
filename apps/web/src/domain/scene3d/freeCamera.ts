import type { CameraSample, FreeCameraInterpolation, FreeCameraKey as WireFreeCameraKey } from '../../shared/desktop/dto';
import { quaternionToSourceYawPitch } from './scene3dView/cameraMath';

export type FreeCameraKey = WireFreeCameraKey;
export type { FreeCameraInterpolation };

export interface FreeCameraControl {
  pose: FreeCameraKey;
  /** Only a draft overrides the native path. The idle inspector rounds the tick to place keys. */
  previewing: boolean;
  onPreview: (pose: FreeCameraKey | null) => void;
  onCommit: (pose: FreeCameraKey) => void;
}

type Vec3 = [number, number, number];
type Vec4 = [number, number, number, number];
type Quaternion = [number, number, number, number];

const RADIANS = Math.PI / 180;
const EPSILON = 1e-6;
const DEFAULT_PREVIEW_FPS = 30;
const MAX_PREVIEW_SAMPLES = 100_000;

/**
 * Resolves the effective shot-wide interpolation mode for a free-camera path.
 * Mirrors `FreeCameraInterpolation::effective_for_keys` in `crates/domain`.
 */
export function effectiveFreeCameraInterpolation(
  keys: readonly FreeCameraKey[],
): FreeCameraInterpolation {
  return keys.some((key) => key.interpolation === 'cubic') ? 'cubic' : 'linear';
}

/**
 * Applies a shot-wide interpolation mode across all authored free-camera keys.
 * Strips `interpolation` for `linear` (the default) so payloads stay minimal
 * and match `#[serde(default, skip_serializing_if = "Option::is_none")]`.
 */
export function applyFreeCameraInterpolation(
  keys: readonly FreeCameraKey[],
  mode: FreeCameraInterpolation,
): FreeCameraKey[] {
  return keys.map((key) => {
    const { interpolation: _ignored, ...base } = key;
    return mode === 'cubic' ? { ...base, interpolation: 'cubic' } : base;
  });
}

export function poseFromSample(sample: CameraSample): FreeCameraKey {
  const [x, y, z, w] = sample.quaternion;
  const roll = Math.atan2(2 * (w * x + y * z), 1 - 2 * (x * x + y * y)) / RADIANS;
  return {
    tick: sample.tick,
    ...sample.position,
    ...quaternionToSourceYawPitch(sample.quaternion),
    roll,
    fov: sample.fov,
  };
}

// Source QAngle uses Z yaw, Y pitch, X roll. Keep roll in the quaternion for native rendering.
export function sampleFromPose(pose: FreeCameraKey, timeSeconds: number): CameraSample {
  const { x, y, z, tick, fov } = pose;
  return {
    position: { x, y, z },
    tick,
    fov,
    timeSeconds,
    quaternion: fromAngles(pose.pitch, pose.yaw, pose.roll),
  };
}

export function translateCamera(pose: FreeCameraKey, forward: number, right: number, up: number): FreeCameraKey {
  const yaw = pose.yaw * RADIANS;
  const pitch = pose.pitch * RADIANS;
  return {
    ...pose,
    x: pose.x + forward * Math.cos(yaw) * Math.cos(pitch) + right * Math.sin(yaw),
    y: pose.y + forward * Math.sin(yaw) * Math.cos(pitch) - right * Math.cos(yaw),
    z: pose.z - forward * Math.sin(pitch) + up,
  };
}

/* ── HLAE clamped C2 cubic spline + qspline math (mirrors crates/hlae/src/camera_sampling.rs) ── */

function dot3(left: Vec3, right: Vec3): number {
  return left[0] * right[0] + left[1] * right[1] + left[2] * right[2];
}

function dot4(left: Quaternion, right: Quaternion): number {
  return left[0] * right[0] + left[1] * right[1] + left[2] * right[2] + left[3] * right[3];
}

function cross(left: Vec3, right: Vec3): Vec3 {
  return [
    left[1] * right[2] - left[2] * right[1],
    left[2] * right[0] - left[0] * right[2],
    left[0] * right[1] - left[1] * right[0],
  ];
}

function unit(vector: Vec3): [number, Vec3] {
  const length = Math.sqrt(dot3(vector, vector));
  if (length > 0) {
    return [length, [vector[0] / length, vector[1] / length, vector[2] / length]];
  }
  return [0, [0, 0, 0]];
}

function multiplyQuat(left: Quaternion, right: Quaternion): Quaternion {
  return [
    left[3] * right[0] + left[0] * right[3] + left[1] * right[2] - left[2] * right[1],
    left[3] * right[1] - left[0] * right[2] + left[1] * right[3] + left[2] * right[0],
    left[3] * right[2] + left[0] * right[1] - left[1] * right[0] + left[2] * right[3],
    left[3] * right[3] - left[0] * right[0] - left[1] * right[1] - left[2] * right[2],
  ];
}

function fromAngles(pitch: number, yaw: number, roll: number): Quaternion {
  const hp = (pitch * RADIANS) * 0.5;
  const hy = (yaw * RADIANS) * 0.5;
  const hr = (roll * RADIANS) * 0.5;
  return multiplyQuat(
    multiplyQuat([0, 0, Math.sin(hy), Math.cos(hy)], [0, Math.sin(hp), 0, Math.cos(hp)]),
    [Math.sin(hr), 0, 0, Math.cos(hr)],
  );
}

function quaternionToAngles([x, y, z, w]: Quaternion): { pitch: number; yaw: number; roll: number } {
  const sinPitch = Math.max(-1, Math.min(1, 2 * (w * y - z * x)));
  let yawRad: number;
  let rollRad: number;
  if (Math.abs(sinPitch) >= 1 - 1e-12) {
    yawRad = 2 * Math.atan2(z, w);
    rollRad = 0;
  } else {
    yawRad = Math.atan2(2 * (w * z + x * y), 1 - 2 * (y * y + z * z));
    rollRad = Math.atan2(2 * (w * x + y * z), 1 - 2 * (x * x + y * y));
  }
  return {
    pitch: Math.asin(sinPitch) / RADIANS,
    yaw: yawRad / RADIANS,
    roll: rollRad / RADIANS,
  };
}

function angleAxis(start: Quaternion, end: Quaternion): [number, Vec3] {
  const relative = multiplyQuat([-start[0], -start[1], -start[2], start[3]], end);
  const [sine, axis] = unit([relative[0], relative[1], relative[2]]);
  return [2 * Math.atan2(sine, dot4(start, end)), axis];
}

function rotateQuat(start: Quaternion, vector: Vec3): Quaternion {
  const [angle, axis] = unit(vector);
  const half = angle * 0.5;
  const sine = Math.sin(half);
  const cosine = Math.cos(half);
  return multiplyQuat(start, [axis[0] * sine, axis[1] * sine, axis[2] * sine, cosine]);
}

function slerpQuat(start: Quaternion, end: Quaternion, amount: number): Quaternion {
  const [angle, axis] = angleAxis(start, end);
  return rotateQuat(start, [axis[0] * angle * amount, axis[1] * angle * amount, axis[2] * angle * amount]);
}

function transformRate(axis: Vec3, angle: number, toRate: boolean, input: Vec3): Vec3 {
  if (angle <= EPSILON) return input;
  const sine = Math.sin(angle);
  const cosine = Math.cos(angle);
  const first = toRate ? sine / angle : (0.5 * angle * sine) / (1 - cosine);
  const second = toRate ? (cosine - 1) / angle : 0.5 * angle;
  const along = dot3(input, axis);
  const perpendicular = cross(axis, input);
  const normal = cross(perpendicular, axis);
  return [
    along * axis[0] + first * normal[0] + second * perpendicular[0],
    along * axis[1] + first * normal[1] + second * perpendicular[1],
    along * axis[2] + first * normal[2] + second * perpendicular[2],
  ];
}

function rateCorrection(axis: Vec3, angle: number, input: Vec3): Vec3 {
  if (angle <= EPSILON) return [0, 0, 0];
  const sine = Math.sin(angle);
  const cosine = Math.cos(angle);
  const normal = cross(cross(axis, input), axis);
  const along = dot3(input, axis);
  const first = (0.5 * (dot3(input, input) - along * along) * (angle - sine)) / (1 - cosine);
  const second = (along * (angle * sine - 2 * (1 - cosine))) / (angle * (1 - cosine));
  return [
    first * axis[0] + second * normal[0],
    first * axis[1] + second * normal[1],
    first * axis[2] + second * normal[2],
  ];
}

interface QuaternionSpline {
  readonly intervals: readonly number[];
  readonly angles: readonly number[];
  readonly axes: readonly Vec3[];
  readonly rates: readonly Vec3[];
}

function buildQuaternionSpline(times: readonly number[], rotations: readonly Quaternion[]): QuaternionSpline {
  const count = times.length;
  const intervals: number[] = [];
  const angles: number[] = [];
  const axes: Vec3[] = [];
  for (let i = 0; i < count - 1; i += 1) {
    intervals.push(times[i + 1]! - times[i]!);
    const [angle, axis] = angleAxis(rotations[i]!, rotations[i + 1]!);
    angles.push(angle);
    axes.push(axis);
  }
  const rates: Vec3[] = Array.from({ length: count }, () => [0, 0, 0]);
  const diagonal = Array.from({ length: count }, () => 0);
  const lower = Array.from({ length: count }, () => 0);
  const upper = Array.from({ length: count }, () => 0);

  // HLAE calls maxit=2 with a do/while post-increment: up to THREE passes.
  for (let pass = 0; pass < 3; pass += 1) {
    const previous: Vec3[] = rates.map((r) => [r[0], r[1], r[2]]);
    for (let index = 1; index < count - 1; index += 1) {
      const dtPrev = intervals[index - 1]!;
      const dtNext = intervals[index]!;
      lower[index] = 2 / dtPrev;
      diagonal[index] = 4 / dtPrev + 4 / dtNext;
      upper[index] = 2 / dtNext;
      const correction = rateCorrection(axes[index - 1]!, angles[index - 1]!, previous[index]!);
      const aPrev = angles[index - 1]!;
      const axPrev = axes[index - 1]!;
      const aNext = angles[index]!;
      const axNext = axes[index]!;
      rates[index] = [
        6 * ((aPrev * axPrev[0]) / (dtPrev * dtPrev) + (aNext * axNext[0]) / (dtNext * dtNext)) - correction[0],
        6 * ((aPrev * axPrev[1]) / (dtPrev * dtPrev) + (aNext * axNext[1]) / (dtNext * dtNext)) - correction[1],
        6 * ((aPrev * axPrev[2]) / (dtPrev * dtPrev) + (aNext * axNext[2]) / (dtNext * dtNext)) - correction[2],
      ];
    }
    for (let index = 1; index < count - 2; index += 1) {
      const factor = lower[index + 1]! / diagonal[index]!;
      diagonal[index + 1] = diagonal[index + 1]! - upper[index]! * factor;
      const transformed = transformRate(axes[index]!, angles[index]!, true, rates[index]!);
      const nextRate = rates[index + 1]!;
      nextRate[0] -= transformed[0] * factor;
      nextRate[1] -= transformed[1] * factor;
      nextRate[2] -= transformed[2] * factor;
    }
    const lastInterior = count - 2;
    const lastDiag = diagonal[lastInterior]!;
    rates[lastInterior] = [
      rates[lastInterior]![0] / lastDiag,
      rates[lastInterior]![1] / lastDiag,
      rates[lastInterior]![2] / lastDiag,
    ];
    for (let index = count - 3; index >= 1; index -= 1) {
      const transformed = transformRate(axes[index]!, angles[index]!, false, rates[index + 1]!);
      const diag = diagonal[index]!;
      const u = upper[index]!;
      const cur = rates[index]!;
      rates[index] = [
        (cur[0] - u * transformed[0]) / diag,
        (cur[1] - u * transformed[1]) / diag,
        (cur[2] - u * transformed[2]) / diag,
      ];
    }
    let diffSq = 0;
    for (let index = 0; index < count; index += 1) {
      const now = rates[index]!;
      const before = previous[index]!;
      const d0 = now[0] - before[0];
      const d1 = now[1] - before[1];
      const d2 = now[2] - before[2];
      diffSq += d0 * d0 + d1 * d1 + d2 * d2;
    }
    if (Math.sqrt(diffSq) <= EPSILON) break;
  }

  return { intervals, angles, axes, rates };
}

function evalQuaternionSpline(spline: QuaternionSpline, index: number, amount: number, start: Quaternion): Quaternion {
  const interval = spline.intervals[index]!;
  const axis = spline.axes[index]!;
  const angle = spline.angles[index]!;
  const finish = transformRate(axis, angle, false, spline.rates[index + 1]!);
  const startRate = spline.rates[index]!;
  const previous = amount - 1;
  const displacement: Vec3 = [0, 0, 0];
  for (let i = 0; i < 3; i += 1) {
    const end = axis[i]! * angle;
    const first = startRate[i]! * interval;
    const second = finish[i]! * interval - 3 * end;
    displacement[i] = ((amount * end + previous * second) * amount + previous * previous * first) * amount;
  }
  return rotateQuat(start, displacement);
}

function roundHalfAwayFromZero(value: number): number {
  return value < 0 ? -Math.round(-value) : Math.round(value);
}

function serializedCameraValue(value: number): number {
  const trunc = Math.trunc(value);
  return trunc + roundHalfAwayFromZero((value - trunc) * 1_000_000) / 1_000_000;
}

function clampedSlopes(times: readonly number[], values: readonly Vec4[]): Vec4[] {
  const count = times.length;
  const diagonal = Array.from({ length: count }, () => 1);
  const upper = Array.from({ length: count }, () => 0);
  const rhs: Vec4[] = Array.from({ length: count }, () => [0, 0, 0, 0]);
  for (let index = 1; index < count - 1; index += 1) {
    const before = times[index]! - times[index - 1]!;
    const after = times[index + 1]! - times[index]!;
    const factor = after / diagonal[index - 1]!;
    diagonal[index] = 2 * (before + after) - factor * upper[index - 1]!;
    upper[index] = before;
    for (let axis = 0; axis < 4; axis += 1) {
      rhs[index]![axis] = 3 * (
        (after * (values[index]![axis]! - values[index - 1]![axis]!)) / before
        + (before * (values[index + 1]![axis]! - values[index]![axis]!)) / after
      ) - factor * rhs[index - 1]![axis]!;
    }
  }
  for (let index = count - 2; index >= 1; index -= 1) {
    const u = upper[index]!;
    const d = diagonal[index]!;
    for (let axis = 0; axis < 4; axis += 1) {
      rhs[index]![axis] = (rhs[index]![axis]! - u * rhs[index + 1]![axis]!) / d;
    }
  }
  return rhs;
}

function hermite(start: number, end: number, startSlope: number, endSlope: number, amount: number): number {
  const square = amount * amount;
  const cube = square * amount;
  return (2 * cube - 3 * square + 1) * start
    + (cube - 2 * square + amount) * startSlope
    + (-2 * cube + 3 * square) * end
    + (cube - square) * endSlope;
}

function partitionPoint<T>(items: readonly T[], predicate: (item: T) => boolean): number {
  let lo = 0;
  let hi = items.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (predicate(items[mid]!)) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

function sortedKeys(keys: readonly FreeCameraKey[]): FreeCameraKey[] {
  return keys.toSorted((left, right) => left.tick - right.tick);
}

function buildCubicPath(keys: readonly FreeCameraKey[], baseTick: number, tickRate: number) {
  const times = keys.map((key) => serializedCameraValue((key.tick - baseTick) / tickRate));
  for (let i = 1; i < times.length; i += 1) {
    if (times[i]! <= times[i - 1]!) return null;
  }
  const values: Vec4[] = keys.map((key) => [
    serializedCameraValue(key.x),
    serializedCameraValue(key.y),
    serializedCameraValue(key.z),
    serializedCameraValue(key.fov),
  ]);
  const rotations: Quaternion[] = [];
  for (const key of keys) {
    let quaternion = fromAngles(
      serializedCameraValue(key.pitch),
      serializedCameraValue(key.yaw),
      serializedCameraValue(key.roll),
    );
    const previous = rotations[rotations.length - 1];
    if (previous !== undefined && dot4(previous, quaternion) < 0) {
      quaternion = [-quaternion[0], -quaternion[1], -quaternion[2], -quaternion[3]];
    }
    rotations.push(quaternion);
  }
  const slopes = clampedSlopes(times, values);
  const spline = buildQuaternionSpline(times, rotations);
  return { times, values, slopes, rotations, spline };
}

function evaluatePathSample(
  path: NonNullable<ReturnType<typeof buildCubicPath>>,
  time: number,
  tick: number,
  useCubic: boolean,
): CameraSample {
  const end = path.times.length - 1;
  const clampedTime = Math.max(path.times[0]!, Math.min(path.times[end]!, time));
  const left = Math.min(
    end - 1,
    Math.max(0, partitionPoint(path.times, (value) => value <= clampedTime) - 1),
  );
  const interval = path.times[left + 1]! - path.times[left]!;
  const amount = interval > 0 ? (clampedTime - path.times[left]!) / interval : 0;
  const sampled: Vec4 = [0, 0, 0, 0];
  for (let axis = 0; axis < 4; axis += 1) {
    sampled[axis] = useCubic
      ? hermite(
          path.values[left]![axis]!,
          path.values[left + 1]![axis]!,
          path.slopes[left]![axis]! * interval,
          path.slopes[left + 1]![axis]! * interval,
          amount,
        )
      : path.values[left]![axis]! * (1 - amount) + path.values[left + 1]![axis]! * amount;
  }
  const quaternion = useCubic
    ? evalQuaternionSpline(path.spline, left, amount, path.rotations[left]!)
    : slerpQuat(path.rotations[left]!, path.rotations[left + 1]!, amount);
  return {
    timeSeconds: clampedTime,
    tick,
    position: { x: sampled[0], y: sampled[1], z: sampled[2] },
    quaternion,
    fov: Math.max(1, Math.min(179, sampled[3])),
  };
}

/**
 * Evaluates a free-camera pose at `tick`, matching `linear_key_at` or
 * `cubic_key_at` in `crates/hlae/src/camera_sampling.rs`.
 */
export function evaluateFreeCameraPoseAtTick(
  keys: readonly FreeCameraKey[],
  tick: number,
  tickRate: number,
): FreeCameraKey | null {
  if (keys.length === 0 || !Number.isFinite(tickRate) || tickRate < 1 || tickRate > 256) {
    return null;
  }
  const ordered = sortedKeys(keys);
  const mode = effectiveFreeCameraInterpolation(ordered);
  const withMode = (pose: Omit<FreeCameraKey, 'interpolation'>): FreeCameraKey => (
    mode === 'cubic' ? { ...pose, interpolation: 'cubic' } : pose
  );
  const first = ordered[0]!;
  const last = ordered[ordered.length - 1]!;
  if (tick <= first.tick) {
    return withMode({ tick, x: first.x, y: first.y, z: first.z, yaw: first.yaw, pitch: first.pitch, roll: first.roll, fov: first.fov });
  }
  if (tick >= last.tick) {
    return withMode({ tick, x: last.x, y: last.y, z: last.z, yaw: last.yaw, pitch: last.pitch, roll: last.roll, fov: last.fov });
  }
  const right = partitionPoint(ordered, (key) => key.tick < tick);
  const exact = ordered[right];
  if (exact !== undefined && exact.tick === tick) {
    return withMode({ tick: exact.tick, x: exact.x, y: exact.y, z: exact.z, yaw: exact.yaw, pitch: exact.pitch, roll: exact.roll, fov: exact.fov });
  }
  const previous = ordered[right - 1]!;
  const next = ordered[right]!;
  const span = next.tick - previous.tick;
  const fraction = span > 0 ? (tick - previous.tick) / span : 0;

  if (mode === 'linear' || ordered.length < 3) {
    const amount = mode === 'cubic' ? fraction * fraction * (3 - 2 * fraction) : fraction;
    const blend = (a: number, b: number) => a + (b - a) * amount;
    const start = fromAngles(previous.pitch, previous.yaw, previous.roll);
    let end = fromAngles(next.pitch, next.yaw, next.roll);
    if (dot4(start, end) < 0) {
      end = [-end[0], -end[1], -end[2], -end[3]];
    }
    const rotation = quaternionToAngles(slerpQuat(start, end, amount));
    return withMode({
      tick,
      x: blend(previous.x, next.x),
      y: blend(previous.y, next.y),
      z: blend(previous.z, next.z),
      yaw: rotation.yaw,
      pitch: rotation.pitch,
      roll: rotation.roll,
      fov: blend(previous.fov, next.fov),
    });
  }

  const baseTick = first.tick;
  const path = buildCubicPath(ordered, baseTick, tickRate);
  if (path === null) return null;
  const targetTime = serializedCameraValue((tick - baseTick) / tickRate);
  const sample = evaluatePathSample(path, targetTime, tick, true);
  const rotation = quaternionToAngles(sample.quaternion);
  return withMode({
    tick,
    x: sample.position.x,
    y: sample.position.y,
    z: sample.position.z,
    yaw: rotation.yaw,
    pitch: rotation.pitch,
    roll: rotation.roll,
    fov: sample.fov,
  });
}

/**
 * Samples a free-camera path at presentation rate, matching `free_shot`
 * (`crates/runtime/src/camera_planning/mod.rs`) and `sample_camera_shot`
 * (`crates/hlae/src/camera_sampling.rs`).
 */
export function sampleFreeCameraPath(
  keys: readonly FreeCameraKey[],
  startTick: number,
  endTick: number,
  tickRate: number,
  fps: number = DEFAULT_PREVIEW_FPS,
): CameraSample[] {
  if (
    keys.length === 0
    || endTick <= startTick
    || !Number.isFinite(tickRate)
    || tickRate < 1
    || tickRate > 256
    || fps < 1
    || fps > 240
  ) {
    return [];
  }
  const ordered = sortedKeys(keys);
  const useCubic = effectiveFreeCameraInterpolation(ordered) === 'cubic';
  const startKey = evaluateFreeCameraPoseAtTick(ordered, startTick, tickRate);
  const endKey = evaluateFreeCameraPoseAtTick(ordered, endTick, tickRate);
  if (startKey === null || endKey === null) return [];

  const keyframes: FreeCameraKey[] = [startKey];
  if (ordered.length > 1) {
    for (const key of ordered) {
      if (key.tick > startTick && key.tick < endTick) keyframes.push(key);
    }
  }
  keyframes.push(endKey);

  // Match `free_shot` >=4-knot densification for smooth/cubic paths with 2 or 3 keys.
  if (useCubic && keyframes.length < 4 && endTick - startTick >= 3) {
    const authored = [...keyframes];
    const insertTicks: number[] = [];
    while (keyframes.length + insertTicks.length < 4) {
      const combined = [...keyframes.map((key) => key.tick), ...insertTicks].toSorted((a, b) => a - b);
      let bestLeft = -1;
      let bestRight = -1;
      let bestSpan = 1;
      for (let i = 0; i < combined.length - 1; i += 1) {
        const leftTick = combined[i]!;
        const rightTick = combined[i + 1]!;
        const span = rightTick - leftTick;
        if (span >= 2 && span > bestSpan) {
          bestSpan = span;
          bestLeft = leftTick;
          bestRight = rightTick;
        }
      }
      if (bestLeft < 0) break;
      insertTicks.push(bestLeft + Math.floor((bestRight - bestLeft) / 2));
    }
    for (const tick of insertTicks) {
      const sampled = evaluateFreeCameraPoseAtTick(authored, tick, tickRate);
      if (sampled !== null) keyframes.push(sampled);
    }
    keyframes.sort((left, right) => left.tick - right.tick);
  }

  const duration = (endTick - startTick) / tickRate;
  const intervals = Math.ceil(duration * fps);
  if (intervals >= MAX_PREVIEW_SAMPLES) return [];

  const cubicEnabled = useCubic && keyframes.length >= 4;
  const path = buildCubicPath(keyframes, startTick, tickRate);
  if (path === null) {
    return [sampleFromPose(startKey, 0), sampleFromPose(endKey, duration)];
  }

  const samples: CameraSample[] = [];
  for (let index = 0; index <= intervals; index += 1) {
    const time = Math.min(duration, index / fps);
    samples.push(evaluatePathSample(path, time, startTick + time * tickRate, cubicEnabled));
  }

  if (!cubicEnabled) {
    for (let index = 0; index < keyframes.length; index += 1) {
      const key = keyframes[index]!;
      const time = path.times[index]!;
      samples.push(evaluatePathSample(path, time, key.tick, false));
    }
    samples.sort((left, right) => left.tick - right.tick);
    const deduped: CameraSample[] = [];
    for (const sample of samples) {
      const previous = deduped[deduped.length - 1];
      if (previous === undefined || previous.tick !== sample.tick) {
        deduped.push(sample);
      }
    }
    return deduped;
  }

  return samples;
}
