import { describe, expect, it } from 'vitest';

import {
  applyFreeCameraInterpolation,
  effectiveFreeCameraInterpolation,
  evaluateFreeCameraPoseAtTick,
  sampleFreeCameraPath,
  sampleFromPose,
  type FreeCameraKey,
} from './freeCamera';

function makeKey(
  tick: number,
  x: number,
  y: number,
  yaw: number,
  fov: number,
  interpolation?: 'linear' | 'cubic',
): FreeCameraKey {
  return {
    tick,
    x,
    y,
    z: 0,
    yaw,
    pitch: 0,
    roll: 0,
    fov,
    ...(interpolation === undefined ? {} : { interpolation }),
  };
}

describe('freeCamera interpolation and spline preview sampling', () => {
  it('resolves shot-wide interpolation and normalizes keys on toggle', () => {
    const linear = [makeKey(100, 0, 0, 0, 90), makeKey(164, 100, 0, 90, 70)];
    expect(effectiveFreeCameraInterpolation(linear)).toBe('linear');

    const cubic = applyFreeCameraInterpolation(linear, 'cubic');
    expect(effectiveFreeCameraInterpolation(cubic)).toBe('cubic');
    expect(cubic.every((key) => key.interpolation === 'cubic')).toBe(true);

    // Any cubic key makes the whole path cubic, matching Rust `effective_for_keys`.
    expect(effectiveFreeCameraInterpolation([linear[0]!, cubic[1]!])).toBe('cubic');

    const backToLinear = applyFreeCameraInterpolation(cubic, 'linear');
    expect(effectiveFreeCameraInterpolation(backToLinear)).toBe('linear');
    expect(backToLinear.every((key) => !('interpolation' in key))).toBe(true);
  });

  it('matches Rust two-key smoothstep (3t^2 - 2t^3) and linear evaluation', () => {
    const twoLinear = [makeKey(100, 0, 0, 0, 90), makeKey(164, 100, 0, 90, 70)];
    const linearQuarter = evaluateFreeCameraPoseAtTick(twoLinear, 116, 64)!;
    expect(linearQuarter.x).toBeCloseTo(25, 6);
    expect(linearQuarter.fov).toBeCloseTo(85, 6);
    expect(linearQuarter.yaw).toBeCloseTo(22.5, 4);

    const twoCubic = applyFreeCameraInterpolation(twoLinear, 'cubic');
    const cubicQuarter = evaluateFreeCameraPoseAtTick(twoCubic, 116, 64)!;
    // t = 0.25 => 3*(0.25)^2 - 2*(0.25)^3 = 0.15625 (matches Rust camera_sampling.rs test).
    expect(cubicQuarter.x).toBeCloseTo(15.625, 6);
    expect(cubicQuarter.fov).toBeCloseTo(90 - 20 * 0.15625, 6);
    expect(cubicQuarter.yaw).toBeCloseTo(90 * 0.15625, 4);

    // Endpoints hold beyond either end.
    expect(evaluateFreeCameraPoseAtTick(twoCubic, 50, 64)!.x).toBe(0);
    expect(evaluateFreeCameraPoseAtTick(twoCubic, 250, 64)!.x).toBe(100);
  });

  it('matches clamped C2 cubic + qspline sampling across 3-key and 4-key paths', () => {
    const fourKeys = applyFreeCameraInterpolation([
      makeKey(100, 0, 0, 0, 90),
      makeKey(132, 40, 30, 35, 82),
      makeKey(164, 80, 10, 70, 76),
      makeKey(196, 120, 40, 90, 70),
    ], 'cubic');

    const samples = sampleFreeCameraPath(fourKeys, 100, 196, 64, 64);
    expect(samples).toHaveLength(97);
    const expected = samples[48]!; // tick 148
    const evaluated = evaluateFreeCameraPoseAtTick(fourKeys, 148, 64)!;
    expect(evaluated.x).toBeCloseTo(expected.position.x, 4);
    expect(evaluated.y).toBeCloseTo(expected.position.y, 4);
    expect(evaluated.fov).toBeCloseTo(expected.fov, 4);

    const qEval = sampleFromPose(evaluated, 0).quaternion;
    const dot = Math.abs(
      qEval[0] * expected.quaternion[0]
      + qEval[1] * expected.quaternion[1]
      + qEval[2] * expected.quaternion[2]
      + qEval[3] * expected.quaternion[3],
    );
    expect(dot).toBeGreaterThan(1 - 1e-5);

    // Cubic path diverges smoothly from piecewise linear on interior intervals (e.g. tick 116).
    const linearKeys = applyFreeCameraInterpolation(fourKeys, 'linear');
    const cubicQuarter = evaluateFreeCameraPoseAtTick(fourKeys, 116, 64)!;
    const linearQuarter = evaluateFreeCameraPoseAtTick(linearKeys, 116, 64)!;
    expect(Math.abs(cubicQuarter.y - linearQuarter.y)).toBeGreaterThan(0.5);

    // 3-key cubic path densifies to >=4 knots and produces finite smooth samples.
    const threeKeys = applyFreeCameraInterpolation([
      makeKey(100, 0, 0, 0, 90),
      makeKey(132, 50, 40, 45, 80),
      makeKey(164, 100, 0, 90, 70),
    ], 'cubic');
    const threeSamples = sampleFreeCameraPath(threeKeys, 100, 164, 64, 30);
    expect(threeSamples.length).toBeGreaterThan(20);
    const midSample = threeSamples[Math.floor(threeSamples.length / 4)]!;
    expect(midSample.position.y).toBeGreaterThan(0);
    expect(midSample.position.y).toBeLessThan(40);
  });

  it('preserves exact authored keyframe corners in linear mode', () => {
    const keys = [
      makeKey(100, 0, 0, 0, 90),
      makeKey(117, 100, 50, 45, 80),
      makeKey(164, 200, 0, 90, 70),
    ];
    const samples = sampleFreeCameraPath(keys, 100, 164, 64, 30);
    const corner = samples.find((sample) => sample.tick === 117);
    expect(corner).toBeDefined();
    expect(corner!.position.x).toBeCloseTo(100, 4);
    expect(corner!.position.y).toBeCloseTo(50, 4);
  });
});
