import { describe, expect, it } from 'vitest';

import { SMOKE_BLAST_SECONDS, type SmokeBlast, SmokeBlastField } from './smokeBlast';
import { SMOKE_CELL, SMOKE_EDGE, type SmokeVoxelRuns } from './smokeGrid';
import type { Point3 } from './sceneMath';

const RANGE = SMOKE_EDGE ** 3;
const lower = 16 * (1 + SMOKE_EDGE + SMOKE_EDGE ** 2);
const centre = lower + 3 * SMOKE_EDGE ** 2;
const half = SMOKE_CELL / 2;
const origin: Point3 = [0, 0, 0];
const burst: SmokeBlast = { tick: 64, position: [half, half, half] };
const RATE = 64;
const cell = (runs: SmokeVoxelRuns, index: number) =>
  runs.find(([start, length]) => start <= index && index < start + length)?.[2] ?? 0;

describe('HE smoke attenuation', () => {
  it('attenuates an eligible active source locally and restores the original runs', () => {
    const field = new SmokeBlastField();
    const source: SmokeVoxelRuns = [[0, 1, 255], [lower, 1, 255], [centre - 1, 3, 255], [RANGE - 1, 1, 32]];
    const runs = (tick: number, smokeStartTick = 0) =>
      field.runs('cloud', source, origin, smokeStartTick, [burst], tick, RATE);

    expect(runs(63)).toBe(source);
    expect(runs(64)).toBe(source);
    expect(runs(69)).toBe(source);
    expect(runs(80, 50)).toBe(source);
    expect(runs(80)).toEqual([[0, 1, 255], [lower, 1, 255], [centre - 1, 3, 5], [RANGE - 1, 1, 32]]);
    expect(cell(runs(64 + 2.5 * RATE), centre)).toBeGreaterThan(5);
    expect(runs(64 + SMOKE_BLAST_SECONDS * RATE)).toBe(source);
  });

  it('takes the minimum of overlapping bursts regardless of order and preserves omitted zero cells', () => {
    const field = new SmokeBlastField();
    const source: SmokeVoxelRuns = [[centre - 15, 1, 255], [centre - 1, 1, 1], [centre, 10, 255], [centre + 15, 1, 32]];
    const other: SmokeBlast = { tick: 78, position: [half + 100, half, half] };
    const run = (blasts: readonly SmokeBlast[]) => field.runs('cloud', source, origin, 0, blasts, 94, RATE);
    const combined = run([burst, other]);
    const first = run([burst]);
    const second = run([other]);

    expect(combined).toEqual(run([other, burst]));
    expect(cell(combined, centre - 1)).toBe(0);
    for (let index = centre - 15; index <= centre + 15; index += 1) {
      expect(cell(combined, index)).toBe(Math.min(cell(first, index), cell(second, index)));
    }
  });

  it('reuses byte-identical output for repeated sampling within one field', () => {
    const field = new SmokeBlastField();
    const source: SmokeVoxelRuns = [[centre, 3, 255]];
    const active = field.runs('cloud', source, origin, 0, [burst], 80, RATE);
    expect(field.runs('cloud', source, origin, 0, [{ ...burst }], 80, RATE)).toBe(active);
    expect(field.runs('cloud', source, origin, 0, [burst], 81, RATE)).toBe(active);
    expect(field.runs('cloud', source, [960, 0, 0], 0, [burst], 80, RATE)).toBe(source);
    expect(field.runs('cloud', source, origin, 0, [{ tick: 110, position: burst.position }], 80, RATE)).toBe(source);

    const afterReset = new SmokeBlastField().runs('cloud', source, origin, 0, [burst], 80, RATE);
    expect(afterReset).toEqual(active);
    expect(afterReset).not.toBe(active);
  });

  it('reuses identical rewound shapes after the same cloud has changed', () => {
    const field = new SmokeBlastField();
    const source: SmokeVoxelRuns = [[centre, 3, 255]];
    const sample = (tick: number) => field.runs('cloud', source, origin, 0, [burst], tick, RATE);
    const opening = sample(80);
    const filling = sample(224);
    expect(filling).not.toEqual(opening);
    expect(sample(80)).toBe(opening);
    expect(sample(224)).toBe(filling);
  });

  it('bounds the number and size of recent smoke shapes', () => {
    const field = new SmokeBlastField();
    const source: SmokeVoxelRuns = [[0, 1, 32], [centre, 1, 255]];
    const sample = (shape: SmokeVoxelRuns) => field.runs('cloud', shape, origin, 0, [burst], 80, RATE);
    const first = sample(source);
    for (let i = 1; i <= 64; i += 1) sample([[i, 1, 32], [centre, 1, 255]]);
    expect(sample(source)).not.toBe(first);

    const split: SmokeVoxelRuns = Array.from({ length: 12_000 }, (_, index) => [12_000 + index, 1, index % 2 === 0 ? 255 : 32]);
    const large = sample(split);
    expect(large.length).toBeGreaterThan(8_192);
    sample([[0, 1, 32], ...split]);
    expect(sample(split)).not.toBe(large);

    const whole: SmokeVoxelRuns = Array.from({ length: RANGE }, (_, index) => [index, 1, index % 2 === 0 ? 255 : 32]);
    const oversized = sample(whole);
    expect(oversized.length).toBeGreaterThan(16_384);
    field.runs('other cloud', whole, origin, 0, [burst], 80, RATE);
    expect(sample(whole)).not.toBe(oversized);
  });
});
