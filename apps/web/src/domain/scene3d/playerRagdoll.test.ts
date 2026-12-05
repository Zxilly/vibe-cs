import { describe, expect, it } from 'vitest';

import { createRagdollRig, RAGDOLL_HZ, RAGDOLL_SECONDS, sampleRagdoll, simulateRagdoll,
  type RagdollLaunch, type RagdollSurfaceQuery,
} from './playerRagdoll';

// Worldmodel bind-pose joint centres, rounded to hundredths of a Source unit.
const joints = [
  ['pelvis', -2.85, 0, 42.82], ['spine_2', -2.3, 0, 52.54], ['neck_0', -3.09, 0, 65.29], ['head_0', -1.36, 0, 70.78],
  ['arm_upper_l', -3.34, 7.18, 61.66], ['arm_lower_l', -4.5, 14.7, 52.65], ['hand_l', -1.24, 20.96, 44.11],
  ['arm_upper_r', -3.34, -7.18, 61.66], ['arm_lower_r', -4.5, -14.7, 52.65], ['hand_r', -1.24, -20.96, 44.11],
  ['leg_upper_l', -1.94, 3.69, 39.05], ['leg_lower_l', -1.68, 4.4, 21.17], ['ankle_l', -3.54, 4.51, 4.33],
  ['leg_upper_r', -1.94, -3.69, 39.05], ['leg_lower_r', -1.68, -4.4, 21.17], ['ankle_r', -3.54, -4.51, 4.33],
] as const;
const index = new Map(joints.map(([name], i) => [name, i]));
const positions = Float64Array.from(joints.flatMap(([, x, y, z]) => [x, y, z]));
const rig = createRagdollRig(index, positions)!;
const launch: RagdollLaunch = { positions, yaw: 0, velocity: [28, 0, 0], impulse: [-115, 12, 7], hitZone: 'head', groundZ: 0 };
const steps = RAGDOLL_HZ * RAGDOLL_SECONDS;
const sample = (trajectory: ReturnType<typeof simulateRagdoll>, time: number) => {
  const pose = new Float64Array(positions.length);
  sampleRagdoll(trajectory, time, pose);
  return pose;
};
const maximumSpeed = (from: Float64Array, to: Float64Array) =>
  Math.max(...from.map((value, i) => Math.abs(value - to[i]!) * RAGDOLL_HZ));

function expectRestLengths(rest: Float64Array, limit = 0.015): void {
  for (const { a, b, min, max } of rig.distances) {
    if (min !== max) continue;
    const length = Math.hypot(rest[a]! - rest[b]!, rest[a + 1]! - rest[b + 1]!, rest[a + 2]! - rest[b + 2]!);
    expect(Math.abs(length / min - 1)).toBeLessThan(limit);
  }
}

describe('articulated ragdoll', () => {
  it('keeps every radius above a flat floor and settles with grounded torso and extremities by 1.2s', () => {
    const trajectory = simulateRagdoll(rig, launch);
    for (let i = 0; i <= steps * 2; i++) {
      const pose = sample(trajectory, i / (2 * RAGDOLL_HZ));
      for (const [j, joint] of rig.nodes.entries()) expect(pose[j * 3 + 2]!).toBeGreaterThanOrEqual(joint.radius - 0.5);
    }
    const rest = sample(trajectory, 1.2);
    expect(Math.max(...rest.filter((_, i) => i % 3 === 2))).toBeLessThan(10);
    expect(maximumSpeed(sample(trajectory, 1.2 - 1 / RAGDOLL_HZ), rest)).toBeLessThan(2);
    expectRestLengths(rest, 0.005);
  });

  it('uses per-joint heights on a slope and step and pushes loaded joints out of a wall', () => {
    const wall = -42;
    const floorAt = (x: number, y: number) => x * 0.10 + (y > 2 ? 3 : 0);
    const surface: RagdollSurfaceQuery = {
      sampleGround: floorAt,
      resolveCollision: ([x], radius) => x - radius < wall ? { normal: [1, 0, 0], depth: wall + radius - x } : null,
    };
    const trajectory = simulateRagdoll(rig, { ...launch, velocity: [-62, 0, -10], surface });
    let touchedWall = false;
    for (let i = 0; i <= steps * 2; i++) {
      const pose = sample(trajectory, i / (RAGDOLL_HZ * 2));
      for (const [j, joint] of rig.nodes.entries()) {
        const x = pose[j * 3]!, y = pose[j * 3 + 1]!, z = pose[j * 3 + 2]!;
        expect(x - joint.radius).toBeGreaterThanOrEqual(wall);
        expect(z - joint.radius).toBeGreaterThanOrEqual(floorAt(x, y) - 0.00001);
        touchedWall ||= x - joint.radius < wall + 0.1;
      }
    }
    expect(touchedWall).toBe(true);
    const rest = sample(trajectory, 1.2);
    expectRestLengths(rest);
    expect(maximumSpeed(rest, sample(trajectory, 1.2 - 1 / RAGDOLL_HZ))).toBeLessThan(2);
  });

  it('keeps airborne launch height and uses recorded strike bone instead of hitgroup when available', () => {
    const raised = positions.map((value, i) => i % 3 === 2 ? value + 40 : value);
    const inputs = { ...launch, positions: raised, velocity: [0, 0, -40] as const };
    const head = simulateRagdoll(rig, inputs);
    const ankle = simulateRagdoll(rig, { ...inputs, forceBone: index.get('ankle_l')! });
    expect(sample(head, 0)[11]).toBeCloseTo(110.78, 4);
    expect(sample(head, 0.2)[11]!).toBeLessThan(100);
    expect(sample(head, 0.08)).not.toEqual(sample(ankle, 0.08));
    expect(sample(ankle, 1.5)[11]!).toBeLessThan(12);
  });

  it('does not treat an overhead floor as contact for a raised limb', () => {
    const surface: RagdollSurfaceQuery = { sampleGround: (_x, _y, z) => z >= 30 ? 30 : 0 };
    const path = simulateRagdoll(rig, { ...launch, surface });
    expect(sample(path, 0)[11]).toBeCloseTo(70.95, 4);
    const rest = sample(path, 1.5);
    expect(Math.max(...rest.filter((_, i) => i % 3 === 2))).toBeLessThan(10);
    expectRestLengths(rest);
  });

  it('replays the same Float32 trajectory and interpolated poses in any seek order', () => {
    const first = simulateRagdoll(rig, launch), second = simulateRagdoll(rig, launch);
    expect(new Uint8Array(first.keyframes.buffer)).toEqual(new Uint8Array(second.keyframes.buffer));
    expect(first.supportEdges).toEqual(second.supportEdges);
    const ticks = [0, 0.0125, 0.2, 0.83, 1.4, 1.5, 25];
    const forward = ticks.map((time) => sample(first, time));
    const scratch = new Float64Array(positions.length);
    for (const time of ticks.toReversed()) {
      sampleRagdoll(second, time, scratch);
      expect(scratch).toEqual(forward[ticks.indexOf(time)]);
    }
    expect(forward.at(-1)).toEqual(forward.at(-2));
  });

  it('separates a falling body from an overlapping settled pelvis and torso', () => {
    const stationary = { ...launch, velocity: [0, 0, 0] as const };
    const earlier = sample(simulateRagdoll(rig, stationary), 1.5);
    const later = simulateRagdoll(rig, { ...stationary, settledCorpses: [{ points: earlier, activeAfter: 0.5 }] });
    expect(sample(later, 0.3)).toEqual(sample(simulateRagdoll(rig, stationary), 0.3));
    const rest = sample(later, 1.5);
    for (const a of [0, 3]) for (const b of [0, 3]) {
      expect(Math.hypot(rest[a]! - earlier[b]!, rest[a + 1]! - earlier[b + 1]!)).toBeGreaterThan(35);
    }
    for (const [j, joint] of rig.nodes.entries()) expect(rest[j * 3 + 2]!).toBeGreaterThanOrEqual(joint.radius);
    expectRestLengths(rest);
    expect(sample(later, 10)).toEqual(rest);
  });

  it('bakes a flat-floor fall within 2 ms per death at the warm median', () => {
    for (let i = 0; i < 40; i++) simulateRagdoll(rig, launch);
    const samples = Array.from({ length: 60 }, () => {
      const start = performance.now();
      simulateRagdoll(rig, launch);
      return performance.now() - start;
    }).toSorted((a, b) => a - b);
    expect(samples[30]!).toBeLessThanOrEqual(2);
  });
});
