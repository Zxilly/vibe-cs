import { DataUtils } from 'three';
import { describe, expect, it } from 'vitest';

import type { MapLightProbe } from '../../data/mapSceneBinary';
import { bakeSmokeLight, smokeLightField } from './smokeLightProbe';

const box: MapLightProbe = { origin: [0, 0, 0], rows: [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
  scales: [1, 1, 1], mins: [-20, -20, -20], maxs: [20, 20, 20], dimensions: [1, 1, 1], sunDimensions: [1, 1, 1], sun: Uint8Array.of(255), irradiance: new Uint32Array(6) };

describe('static sunlight at smoke voxel centers', () => {
  it('uses the first containing box and the nearest oriented box outside', () => {
    const data = new Uint16Array(32 ** 3 * 4);
    // At y=z=0, center the first x texel on -20 units.
    bakeSmokeLight([{ ...box, sun: Uint8Array.of(0) }, { ...box, origin: [50, 0, 0] }], [290, 310, 310], data);
    expect([0, 1, 2, 3, 4, 5].map(x => DataUtils.fromHalfFloat(data[4 * x + 3]!))).toEqual([0, 0, 0, 1, 1, 1]);
  });

  it('filters a rotated, negatively scaled asymmetric volume at native half texels', () => {
    const data = new Uint16Array(32 ** 3 * 4);
    bakeSmokeLight([{ ...box, rows: [[0, 1, 0], [-1, 0, 0], [0, 0, 1]], scales: [-2, 1, 1],
      dimensions: [2, 1, 1], sunDimensions: [2, 1, 1], irradiance: new Uint32Array(12), sun: Uint8Array.of(0, 255) }], [310, 290, 310], data);
    expect([0, 1, 2].map(y => DataUtils.fromHalfFloat(data[128 * y + 3]!))).toEqual([1, 0.5, 0]);
  });

  it('weights three signed Source cube faces by squared radial direction at every cell', () => {
    // RGB9_E5 red = 1, 2, or 3 for +X, +Y, +Z and zero in the opposite hemisphere.
    const one = (16 << 27) >>> 0;
    const probe = { ...box, irradiance: Uint32Array.of(one + 256, (17 << 27) + 256, (17 << 27) + 384, 0, 0, 0) };
    const data = smokeLightField([probe], [0, 0, 0]);
    expect(DataUtils.fromHalfFloat(data[0]!)).toBe(0);
    expect(DataUtils.fromHalfFloat(data[4 * (32 ** 3 - 1)]!)).toBeCloseTo(2, 2);
  });

  it('reuses the same map and cloud center after seeking through other smoke clouds', () => {
    const probes = [box];
    const original = smokeLightField(probes, [0, 0, 0]);
    smokeLightField(probes, [20, 0, 0]);
    expect(smokeLightField(probes, [0, 0, 0])).toBe(original);
    expect(smokeLightField([box], [0, 0, 0])).not.toBe(original);
  });

  it('keeps unshadowed daylight on maps without sun probes', () => {
    const data = new Uint16Array(32 ** 3 * 4);
    bakeSmokeLight([], [0, 0, 0], data);
    expect(data.every(value => DataUtils.fromHalfFloat(value) === 1)).toBe(true);
  });
});
