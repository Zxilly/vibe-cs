import { expect, it } from 'vitest';

import type { MapLight } from '../../data/vmsc/lighting';
import { createSceneLights } from './mapSceneLight';

/** A light reaching over a box; only the reach matters to the grid. */
const reaching = (low: readonly [number, number, number], high: readonly [number, number, number], channel: number | null = null): MapLight => ({
  frustum: [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]],
  bounds: [[0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]],
  reach: [low, high],
  position: [0, 0, 0, 1],
  color: [1, 2, 3],
  distanceFade: [1, 0],
  skirt: [0, 0],
  angleFade: [1, 0],
  forward: [1, 0, 0],
  segment: [0, 0, 0],
  edge: [1, 1, 0],
  channel,
});

it('lists each light in the cells its reach meets, and bounds the loop by the longest list', () => {
  expect(createSceneLights([])).toBeNull();
  const lights = createSceneLights([reaching([0, 0, 0], [320, 320, 320]), reaching([0, 0, 0], [100, 100, 100], 2)])!;
  // 32 cells along the longest side: ten units each.
  expect(lights.uniforms['lightGridSize']!.value).toEqual([32, 32, 32]);
  expect(lights.defines).toEqual({ MAP_LIGHTS: '' });
  expect(lights.uniforms['lightCellCapacity']!.value).toBe(2);
  const [data, cells] = lights.textures.map((texture) => (texture.image as { data: Float32Array }).data) as [Float32Array, Float32Array];
  const list = (x: number, y: number, z: number) => Array.from(cells.slice((x + 32 * (y + 32 * z)) * 2, (x + 32 * (y + 32 * z)) * 2 + 2));
  expect(list(0, 0, 0)).toEqual([1, 2]);
  expect(list(31, 31, 31)).toEqual([1, 0]);
  // Fourteen texels a light: the colour in the ninth, the shadow mask one-hot in the last.
  const texels = data;
  expect(Array.from(texels.slice(8 * 4, 8 * 4 + 3))).toEqual([1, 2, 3]);
  expect(Array.from(texels.slice(14 * 4 + 13 * 4, 14 * 4 + 14 * 4))).toEqual([0, 0, 1, 0]);
  expect(Array.from(texels.slice(13 * 4, 14 * 4))).toEqual([0, 0, 0, 0]);
});
