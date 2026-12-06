import { MathUtils } from 'three';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';

export type FireSequence = UtilitySpriteAtlas['sequences'][number];
export type FireCurveKey = readonly [time: number, value: number, slope: number];

export function fireCurve(keys: readonly FireCurveKey[], age: number): number {
  let left = keys[0]!;
  if (age <= left[0]) return left[1];
  for (let i = 1; i < keys.length; i++) {
    const right = keys[i]!;
    if (age <= right[0]) {
      const duration = right[0] - left[0];
      const t = (age - left[0]) / duration;
      return MathUtils.lerp(left[1], right[1], t * t * (3 - 2 * t))
        + duration * t * (1 - t) * (left[2] * (1 - t) - right[2] * t);
    }
    left = right;
  }
  return left[1];
}

export function fireFrameAt(sequence: FireSequence, progress: number): FireSequence['frames'][number] {
  let time = progress * sequence.totalTime;
  for (const frame of sequence.frames) {
    if (time < frame.duration) return frame;
    time -= frame.duration;
  }
  return sequence.frames[sequence.frames.length - 1]!;
}
// BasicMovement uses the previous displacement, damping at a 30 Hz
// reference rate, then adds acceleration * dt² on each simulation step.
export const FIRE_ANIMATION_CONFIG = {
  motionStepSeconds: 1 / 64,
  dampingReferenceHz: 30,
} as const;

export const FIRE_MOTION_STEP = FIRE_ANIMATION_CONFIG.motionStepSeconds;

export function fireStepDamping(perReferenceStep: number): number {
  return perReferenceStep ** (FIRE_ANIMATION_CONFIG.dampingReferenceHz * FIRE_MOTION_STEP);
}

export function fireMovement(elapsed: number, velocity: number, acceleration: number, damping: number): number {
  const steps = Math.floor(elapsed / FIRE_MOTION_STEP);
  const decay = damping ** steps;
  const sum = (1 - decay) / (1 - damping);
  const terminalStep = acceleration * FIRE_MOTION_STEP ** 2 / (1 - damping);
  const initialStep = velocity * FIRE_MOTION_STEP - terminalStep;
  const partial = elapsed / FIRE_MOTION_STEP - steps;
  return terminalStep * (steps + partial) + initialStep * damping * (sum + decay * partial);
}
