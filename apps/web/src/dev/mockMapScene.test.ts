import { expect, it } from 'vitest';

import { decodeMapScene } from '../data/mapSceneBinary';
import { mockMapScene } from './mockMapScene';

it('serves a decodable synthetic map that exercises every material path', () => {
  const map = decodeMapScene(mockMapScene());
  expect(new Set(map.materials.map((material) => material.alpha))).toEqual(new Set(['opaque', 'cutout', 'blend', 'additive', 'multiply', 'mod2x']));
  expect(map.materials.some((material) => material.tintMask !== null)).toBe(true);
  expect(map.materials.some((material) => material.texture === null)).toBe(true);
  expect(map.textures.find((texture) => texture.encoding === 'bc1')!.mips.map((mip) => mip.width)).toEqual([16, 8, 4]);
  expect(map.batches.some((batch) => batch.overlay)).toBe(true);
  // The floor is first and lies exactly at z = 0, where the mock players stand.
  const floor = map.batches[0]!;
  const [relief] = map.materials[floor.material]!.surfaceLayers;
  expect(map.textures[relief!.normalRoughness!]!.encoding).toBe('rgba8');
  expect(map.textures[relief!.occlusion!]!.encoding).toBe('r8');
  for (let vertex = 0; vertex < floor.positions.length; vertex += 3) {
    expect(map.origin[2] + floor.positions[vertex + 2]! * map.step[2]).toBe(0);
    expect(Math.abs(map.origin[0] + floor.positions[vertex]! * map.step[0])).toBe(2048);
    expect(Math.abs(map.origin[1] + floor.positions[vertex + 1]! * map.step[1])).toBe(2048);
  }
});

it('carries baked light, layer blends, water, animation and both skies', () => {
  const map = decodeMapScene(mockMapScene());
  expect(new Set(map.materials.flatMap((material) => material.blend === null ? [] : [material.blend.kind]))).toEqual(new Set(['height', 'mask', 'decal']));
  expect(map.materials.some((material) => material.water !== null)).toBe(true);
  expect(map.materials.some((material) => material.animation !== null)).toBe(true);
  expect(map.materials.some((material) => material.scroll[0] !== 0)).toBe(true);
  expect(map.lighting.lightmap).not.toBeNull();
  expect(map.batches[0]!.lightmapUvs).not.toBeNull();
  expect(map.batches.some((batch) => batch.light !== null)).toBe(true);
  for (const stream of ['uvs2', 'paint', 'colors'] as const) expect(map.batches.some((batch) => batch[stream] !== null)).toBe(true);
  expect(map.sky!.batches).toHaveLength(1);
  expect(map.backdrop!.mips.map((mip) => mip.length)).toEqual([1536, 384, 96]);
});
