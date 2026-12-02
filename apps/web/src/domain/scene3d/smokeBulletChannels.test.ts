import { Vector3 } from 'three';
import { describe, expect, it } from 'vitest';

import type { ReplayBulletTrace } from '../../shared/desktop/dto';
import { SmokeBulletChannels, SMOKE_BULLET_SECONDS } from './smokeBulletChannels';

const rate = 64;
const centre = new Vector3(100, 20, -30);
const low = new Vector3(-10, -10, -10);
const high = new Vector3(10, 10, 10);
const hit: ReplayBulletTrace = { tick: 100, start: [50, 30, 20], end: [180, 30, 20] };

describe('recorded smoke bullet channels', () => {
  it('clips finite segments to the local box and retains the channel radius at its edges', () => {
    const { uniforms } = set([
      { ...hit, start: [50, 70, 20], end: [180, 70, 20] },
      { ...hit, end: [60, 30, 20] },
      { ...hit, start: [180, 58, 20], end: [50, 58, 20] },
      hit,
    ]);
    expect(uniforms.smokeBulletCount.value).toBe(2);
    expect(uniforms.smokeBulletStarts.value[0]!.toArray()).toEqual([-50, 0, 0, 0]);
    expect(uniforms.smokeBulletDeltas.value[0]!.toArray()).toEqual([130, 0, 0, 1 / 130 ** 2]);
    expect(uniforms.smokeBulletStarts.value[1]!.toArray()).toEqual([80, 0, -28, 0]);
  });

  it('uses replay time for recovery, late smoke spawns, repeated seeks and cutoff', () => {
    const field = new SmokeBulletChannels();
    const count = (tick: number, born = 0) => {
      field.set([hit], tick, rate, born, centre, low, high);
      return field.uniforms.smokeBulletCount.value;
    };
    expect(count(99)).toBe(0);
    expect(count(116)).toBe(1);
    expect(field.uniforms.smokeBulletStarts.value[0]!.w).toBe(0.25);
    expect(count(116, 101)).toBe(0);
    expect(count(100 + rate * SMOKE_BULLET_SECONDS)).toBe(0);
    expect(count(100)).toBe(1);
    expect(field.uniforms.smokeBulletStarts.value[0]!.w).toBe(0);
  });

  it('reserves the fixed GPU budget for the newest intersections', () => {
    const traces = Array.from({ length: 21 }, (_, i) => ({ ...hit, tick: 80 + i }));
    traces[19] = { ...hit, tick: 99, end: [60, 30, 20] };
    const { uniforms } = set(traces);
    expect(uniforms.smokeBulletCount.value).toBe(16);
    expect(uniforms.smokeBulletStarts.value.map((v) => v.w * rate)).toEqual([0, ...Array.from({ length: 15 }, (_, i) => 2 + i)]);
  });
});

function set(traces: ReplayBulletTrace[]): SmokeBulletChannels {
  const field = new SmokeBulletChannels();
  field.set(traces, 100, rate, 0, centre, low, high);
  return field;
}
