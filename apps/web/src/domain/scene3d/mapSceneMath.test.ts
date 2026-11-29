import { describe, expect, it } from 'vitest';

import type { MapTonemap, MapWater } from '../../data/mapSceneBinary';
import { baseUvTransform, tonemapCurve, waveOctaves, waveOffsets } from './mapSceneMath';

const still = { uvScale: [2, 4] as const, uvOffset: [0.25, 0.5] as const, scroll: [0, 0] as const, animation: null };
const at = (material: Parameters<typeof baseUvTransform>[2], seconds: number) =>
  baseUvTransform([1, 2], [0.1, 0.2], material, [64, 32], seconds);

describe('base coordinates at a time', () => {
  it('folds the grid and the material transform, which time leaves alone', () => {
    expect(at(still, 0)).toEqual([0.2, 0.8, 2.25, 8.5]);
    expect(at(still, 1234.5)).toEqual([0.2, 0.8, 2.25, 8.5]);
  });

  it('steps through the atlas cells, half a texel inside each', () => {
    const animated = { uvScale: [1, 1] as const, uvOffset: [0, 0] as const, scroll: [0, 0] as const,
      animation: { grid: [4, 2] as const, frames: 6, frameSeconds: 0.5, offsetSeconds: 0.25 } };
    // A unit coordinate covers one cell, less half a texel on either side.
    const cell = (seconds: number) => {
      const [u, v, s, t] = baseUvTransform([0, 0], [1, 1], animated, [64, 32], seconds);
      expect(u).toBeCloseTo(1 / 4 - 1 / 64);
      expect(v).toBeCloseTo(1 / 2 - 1 / 32);
      return [(s - 0.5 / 64) * 4, (t - 0.5 / 32) * 2].map(Math.round);
    };
    expect(cell(0)).toEqual([0, 0]);
    expect(cell(0.25)).toEqual([1, 0]);
    expect(cell(1.75)).toEqual([0, 1]);
    expect(cell(2.5)).toEqual([1, 1]);
    // The sixth frame is followed by the first, also before time zero.
    expect(cell(2.75)).toEqual([0, 0]);
    expect(cell(-0.5)).toEqual([1, 1]);
  });

  it('wraps the scroll to one repeat, in either direction', () => {
    const scrolling = { ...still, scroll: [0.25, -0.5] as const };
    expect(at(scrolling, 1)).toEqual([0.2, 0.8, 2.5, 9]);
    expect(at(scrolling, 4)).toEqual([0.2, 0.8, 2.25, 8.5]);
    expect(at(scrolling, 4_000_001)).toEqual([0.2, 0.8, 2.5, 9]);
  });
});

const water = { waveScale: [24, 16], phaseOffset: 0.4, iterations: 3, frequencyWeights: [0.15, 0.3, 0.2], direction: 1.5, speed: 0.8 } as unknown as MapWater;

describe('water waves', () => {
  it('shrinks each octave and moves from the low weight to the high one', () => {
    const octaves = waveOctaves(water);
    expect(octaves.map((octave) => octave[0])).toEqual([24, 24 * 0.4, 24 * 0.4 ** 2, 24 * 0.4 ** 3]);
    expect(octaves.slice(0, 3).map(([, , amplitude, high]) => [amplitude, high])).toEqual([[0.15, 0], [0.3, 0], [0.3, 1]]);
    expect(waveOctaves({ ...water, iterations: 1 }).flat().every(Number.isFinite)).toBe(true);
  });

  it('moves every octave its own way, within one repeat, the same at the same time', () => {
    expect(waveOffsets(water, 0)).toEqual([[0, 0], [0, 0], [0, 0], [0, 0]]);
    const [first, second] = waveOffsets(water, 2);
    const travelled = 2 * 0.8 * 0.5;
    expect(first![0]).toBeCloseTo((Math.sin(1.5) * travelled / Math.sqrt(24)) % 1);
    expect(second![1]).toBeCloseTo((Math.cos(5) * travelled / Math.sqrt(16 * 0.4)) % 1);
    expect(waveOffsets(water, 1e5)).toEqual(waveOffsets(water, 1e5));
    expect(waveOffsets(water, 1e5).flat().every((offset) => offset >= 0 && offset < 1)).toBe(true);
  });
});

/** The filmic curve as published, in two terms that cancel. */
function unsimplified(t: MapTonemap, value: number): number {
  const curve = (x: number) => (x * (x * t.shoulder + t.linearAngle * t.linearStrength) + t.toeStrength * t.toeNum)
    / (x * (x * t.shoulder + t.linearStrength) + t.toeStrength * t.toeDen) - t.toeNum / t.toeDen;
  return curve(Math.min(value * t.scale, t.white)) / curve(t.white);
}

describe('tonemap', () => {
  it.each<[string, MapTonemap]>([
    ['filmic', { scale: 2.8, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1, toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 }],
    ['nearly linear', { scale: 2.24, shoulder: 0, linearStrength: 0.001, linearAngle: 0.001, toeStrength: 1, toeNum: 1, toeDen: 1, white: 2 ** 1.5 }],
  ])('is the published %s curve as one fraction', (_, tonemap) => {
    const { p, q, r, s, u, scale, white, gain } = tonemapCurve(tonemap);
    for (const value of [0, 0.01, 0.18, 0.5, 1, 4]) {
      const x = Math.min(value * scale, white);
      expect(x * (p * x + q) / (x * (r * x + s) + u) * gain).toBeCloseTo(unsimplified(tonemap, value), 9);
    }
  });
});
