import { DataUtils } from 'three';
import { describe, expect, it } from 'vitest';

import type { MapSunProbe } from '../../data/mapSceneBinary';
import { bakeSmokeSun, smokeSunField } from './smokeSunProbe';

const box: MapSunProbe = { origin: [0, 0, 0], rows: [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
  scales: [1, 1, 1], mins: [-20, -20, -20], maxs: [20, 20, 20], dimensions: [1, 1, 1], data: Uint8Array.of(255) };

describe('static sunlight at smoke voxel centers', () => {
  it('uses the first containing box and the nearest oriented box outside', () => {
    const data = new Uint16Array(32 ** 3);
    // At y=z=0, center the first x texel on -20 units.
    bakeSmokeSun([{ ...box, data: Uint8Array.of(0) }, { ...box, origin: [50, 0, 0] }], [290, 310, 310], data);
    expect([0, 1, 2, 3, 4, 5].map(x => DataUtils.fromHalfFloat(data[x]!))).toEqual([0, 0, 0, 1, 1, 1]);
  });

  it('filters a rotated, negatively scaled asymmetric volume at native half texels', () => {
    const data = new Uint16Array(32 ** 3);
    bakeSmokeSun([{ ...box, rows: [[0, 1, 0], [-1, 0, 0], [0, 0, 1]], scales: [-2, 1, 1],
      dimensions: [2, 1, 1], data: Uint8Array.of(0, 255) }], [310, 290, 310], data);
    expect([0, 1, 2].map(y => DataUtils.fromHalfFloat(data[32 * y]!))).toEqual([1, 0.5, 0]);
  });

  it('reuses the same map and cloud center after seeking through other smoke clouds', () => {
    const probes = [box];
    const original = smokeSunField(probes, [0, 0, 0]);
    smokeSunField(probes, [20, 0, 0]);
    expect(smokeSunField(probes, [0, 0, 0])).toBe(original);
    expect(smokeSunField([box], [0, 0, 0])).not.toBe(original);
  });

  it('keeps unshadowed daylight on maps without sun probes', () => {
    const data = new Uint16Array(32 ** 3);
    bakeSmokeSun([], [0, 0, 0], data);
    expect(data.every(value => DataUtils.fromHalfFloat(value) === 1)).toBe(true);
  });
});
