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
