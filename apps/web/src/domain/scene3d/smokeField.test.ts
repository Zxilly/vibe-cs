import { expect, it } from 'vitest';

import { fixedSmoke } from '../../test/fixtures/smokeField';
import { opticalSmokeDensity, sampleSmokeField } from './smokeField';

it('decodes sparse core and edge bytes once and keeps the same two textures through the transition', () => {
  const first = fixedSmoke([[2, 2, 45]], 94);
  const second = fixedSmoke([[1 | 0x8000, 1, 20], [2, 2, 20], [32767 | 0x8000, 1, 9]], 100);
  const track = [...first, ...second];
  const before = sampleSmokeField(track, 93, 64);
  expect(before.current.core).toEqual([]);
  const start = sampleSmokeField(track, 100, 64), half = sampleSmokeField(track, 103.2, 64);
  const held = sampleSmokeField(track, 120, 64);
  expect([start.blend, held.blend]).toEqual([0, 1]);
  expect(half.blend).toBeCloseTo(0.5);
  expect(held.previous).toBe(start.previous);
  expect(held.current).toBe(half.current);
  expect(half.previous.core).toEqual([[2, 2, 45]]);
  expect(half.previous.expanded).toBe(half.previous.core);
  expect(half.current.core).toEqual([[2, 2, 20]]);
  expect(half.current.expanded).toEqual([[1, 3, 20], [32767, 1, 9]]);
  expect(sampleSmokeField(track, 100, 64).current).toBe(start.current);
});

it('reads JSON number arrays, keeps sparse bytes and applies extinction only for light paths', () => {
  const track = [{ tick: 2, server_tick: 1002, cells: [0, 0, 3, 0, 1, 40, 41] }];
  const sample = sampleSmokeField(track, 20, 64);
  expect(sample.serverSeconds).toBe(1020 / 64);
  expect(sample.current.core).toEqual([[0, 1, 1], [1, 1, 40], [2, 1, 41]]);
  expect(opticalSmokeDensity(0)).toBe(0);
  expect(opticalSmokeDensity(40 / 255)).toBeCloseTo(250 / 255);
  expect(opticalSmokeDensity(41 / 255)).toBe(1);
});
