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
  for (let vertex = 0; vertex < floor.positions.length; vertex += 4) {
    expect(map.origin[2] + floor.positions[vertex + 2]! * map.step[2]).toBe(0);
    expect(Math.abs(map.origin[0] + floor.positions[vertex]! * map.step[0])).toBe(2048);
    expect(Math.abs(map.origin[1] + floor.positions[vertex + 1]! * map.step[1])).toBe(2048);
  }
});

it('carries baked light, layer blends, water, animation, post processing and both skies', () => {
  const map = decodeMapScene(mockMapScene());
  expect(new Set(map.materials.flatMap((material) => material.blend === null ? [] : [material.blend.kind]))).toEqual(new Set(['height', 'mask', 'decal']));
  expect(map.materials.some((material) => material.water !== null)).toBe(true);
  expect(map.materials.some((material) => material.animation !== null)).toBe(true);
  expect(map.materials.some((material) => material.scroll[0] !== 0)).toBe(true);
  expect(map.lighting.lightmap).not.toBeNull();
  expect(map.batches[0]!.lightmapUvs).not.toBeNull();
  expect(map.batches.some((batch) => batch.light !== null)).toBe(true);
  for (const stream of ['uvs2', 'paint', 'colors'] as const) expect(map.batches.some((batch) => batch[stream] !== null)).toBe(true);
  expect(map.sky!.batches).toHaveLength(2);
  expect(map.cubes[map.backdrop!.cube]!.mips.map((mip) => mip.length)).toEqual([1536, 384, 96]);
  expect(map.post.bloom!.strengths.every((strength) => strength > 0)).toBe(true);
  // Every branch of the post pass: eye adaptation and a vignette.
  expect([map.post.exposure, map.post.vignette].every((part) => part !== null)).toBe(true);
  // Black stays black, white is warmed and clamped.
  const { size, texels } = map.post.colorCorrection!;
  expect(Array.from(texels.subarray(0, 4))).toEqual([0, 0, 0, 255]);
  expect(Array.from(texels.subarray((size ** 3 - 1) * 4))).toEqual([255, 255, 235, 255]);
});

it('fogs the map and its skybox, and reflects water in every way', () => {
  const map = decodeMapScene(mockMapScene());
  expect([map.fog.gradient !== null, map.sky!.gradient !== null]).toEqual([true, true]);
  // A BC6H sky cube and environment map, and a BC1 cube that colours the cubemap fog.
  expect(map.cubes.map((cube) => cube.encoding)).toEqual(['bc6h', 'bc6h', 'bc1']);
  expect(map.cubes[map.fog.cubemap!.cube]!.encoding).toBe('bc1');
  // Every fog mode, on every alpha mode that takes it.
  const drawn = new Set(map.batches.map((batch) => map.materials[batch.material]!));
  expect(new Set([...drawn].filter((material) => material.water === null && material.fog !== 'tint' || material.alpha !== 'opaque' && material.alpha !== 'cutout')
    .map((material) => `${material.fog} ${material.alpha}`))).toEqual(new Set([
    'fade blend', 'tint multiply', 'fade multiply', 'mod2x mod2x', 'premixed mod2x', 'tint mod2x', 'fade additive', 'tint additive', 'glass blend',
    'tint blend',
  ]));
  // Overlays that modulate with and without light, and a lit additive sheet that glows.
  const lighting = (alpha: string) => new Set([...drawn].filter((material) => material.alpha === alpha).map((material) => material.unlit));
  expect([lighting('multiply'), lighting('mod2x'), lighting('additive')]).toEqual([new Set([false, true]), new Set([false, true]), new Set([false, true])]);
  expect([...drawn].some((material) => material.alpha === 'additive' && !material.unlit && material.selfIllum !== null)).toBe(true);
  const waters = map.materials.flatMap((material) => material.water === null ? [] : [material.water]);
  expect(waters.map((water) => [water.reflectionType, water.capture?.cube ?? null])).toEqual([[1, 1], [0, null], [2, 1], [1, null], [1, null]]);
  // The last one lies in the 3D skybox, and reflects the sky cube there.
  const skyWater = map.sky!.batches.map((batch) => map.materials[batch.material]!.water);
  expect(skyWater.some((water) => water !== null)).toBe(true);
});

it('turns, projects, colours single height layers and decorates seams on both blend paths', () => {
  const map = decodeMapScene(mockMapScene());
  const heights = map.materials.flatMap((material) => material.blend?.kind === 'height' ? [material.blend] : []);
  expect(map.materials.some(({ uv: [, b] }) => b !== 0)).toBe(true);
  expect(map.materials.some((material) => material.projected)).toBe(true);
  // With a tint mask in the height texture's green, tinted everywhere on a projection, and cut out.
  expect(heights.filter((blend) => blend.layers.length === 1).map((blend) => blend.layers[0].uvSet)).toEqual([1, 0, 1]);
  expect(map.materials.some((material) => material.blend?.kind === 'height' && material.alpha === 'cutout')).toBe(true);
  expect(map.materials.some((material) => material.projected && material.alpha === 'cutout' && material.keepBackNormals)).toBe(true);
  const seams = heights.filter((blend) => blend.layers.some((layer) => layer.effects !== null));
  // Each path with two and three layers, and one projected under an overlay.
  expect(new Set(seams.map((blend) => `${blend.newBlending ? 'new' : 'old'} ${blend.layers.length}`)))
    .toEqual(new Set(['old 2', 'old 3', 'new 2', 'new 3']));
  for (const newBlending of [false, true]) {
    expect(seams.some((blend) => blend.newBlending === newBlending && blend.overlay !== null && blend.layers.some((layer) => layer.uvSet === 0)))
      .toBe(true);
  }
  // Lightmapped on the new path and under a plain projection.
  const lightmapped = map.batches.filter((batch) => batch.lightmapUvs !== null).map((batch) => map.materials[batch.material]!);
  expect(lightmapped.some((material) => material.blend?.kind === 'height' && material.blend.newBlending)).toBe(true);
  expect(lightmapped.some((material) => material.projected)).toBe(true);
  expect(seams.some((blend) => blend.layers.some((layer) => layer.normalReplace < 1))).toBe(true);
  expect(new Set(seams.flatMap((blend) => blend.layers.flatMap((layer) => layer.effects === null ? [] : [layer.effects.border.mode]))))
    .toEqual(new Set(['multiply', 'replace', 'mod2x', 'colorize']));
});

it('glows, boosts, adjusts colours, fades, writes translucent depth and tints the layers of a blend apart', () => {
  const { materials, textures, batches } = decodeMapScene(mockMapScene());
  const glowing = materials.flatMap((material) => material.selfIllum === null ? [] : [material.selfIllum]);
  // Lettering left out of the albedo, and a panel coloured by it whose mask scrolls.
  expect(new Set(glowing.map((illum) => illum.albedoFactor))).toEqual(new Set([0, 1]));
  expect(glowing.some((illum) => illum.scroll[0] !== 0)).toBe(true);
  // Adjusted after the tint when lit, before it when unlit; foliage's stops at zero, an overlay's does not.
  expect(new Set(materials.filter((material) => material.colorAdjust !== null).map((material) => material.unlit))).toEqual(new Set([false, true]));
  expect(new Set(materials.filter((material) => material.colorAdjust !== null && !material.unlit).map((material) => material.colorAdjustClamped)))
    .toEqual(new Set([false, true]));
  expect(materials.some((material) => material.colorBoost > 1 && !material.depthTest)).toBe(true);
  expect(materials.some((material) => material.alpha === 'blend' && material.depthWrite)).toBe(true);
  const maskEncoding = (index: number) => textures[index]!.encoding;
  expect(new Set(materials.flatMap((material) => material.tintMaskLayers ? [maskEncoding(material.tintMask!)] : []))).toEqual(new Set(['bc5', 'rg8']));
  expect(new Set(materials.flatMap((material) => material.tintMask === null ? [] : [maskEncoding(material.tintMask)])))
    .toEqual(new Set(['r8', 'bc4', 'bc5', 'rg8']));
  // A crate more than half faded out.
  expect(batches.some((batch) => materials[batch.material]!.alpha === 'opaque' && batch.tints !== null && batch.tints[3]! < 128)).toBe(true);
});

it('lights by every kind of run-time light, from the lightmap and vertex shadows, and through foliage', () => {
  const map = decodeMapScene(mockMapScene());
  const { lights, lightmap } = map.lighting;
  // A perspective barn (falls off from its eye), an orthographic one (directional), omni2 boxes with and without a
  // luminaire segment, and a rect light lighting its front hemisphere alone.
  expect(lights.some((light) => light.position[3] > 0 && light.frustum[3][2] !== 0)).toBe(true);
  expect(lights.some((light) => light.position[3] === 0)).toBe(true);
  expect(lights.some((light) => light.segment.some((value) => value !== 0))).toBe(true);
  expect(lights.some((light) => light.angleFade[1] < 0)).toBe(true);
  // One bounded by its precomputed box.
  expect(lights.some((light) => light.bounds.some((row) => row.some((value) => value !== 0)))).toBe(true);
  // Shadowed from the lightmap's second channel and from the vertices' third.
  expect(lights.map((light) => light.channel).filter((channel) => channel !== null)).toEqual([1, 2]);
  expect([map.textures[lightmap!.shadow]!.encoding, lightmap!.sunChannel]).toEqual(['bc5', 0]);
  expect(map.batches.some((batch) => batch.shadows !== null && batch.lightmapUvs === null)).toBe(true);
  // Lit through in the albedo and in a colour-adjusted texture of its own, with the probes' light from behind; the back
  // faces of a two-sided fence take that light too.
  const through = map.materials.flatMap((material) => material.transmissive === null || !material.twoSided ? [] : [material.transmissive]);
  expect(through.map(({ texture, colorAdjust }) => [texture !== null, colorAdjust !== null])).toEqual([[false, false], [true, true]]);
  const backLit = map.batches.filter((batch) => batch.backLight !== null).map((batch) => map.materials[batch.material]!);
  expect(backLit.map((material) => material.transmissive)).toEqual([...through, null]);
  expect(backLit.at(-1)!.twoSided && !backLit.at(-1)!.keepBackNormals).toBe(true);
  // A run-time light over a pool, which it glints on.
  const pools = map.batches.filter((batch) => map.materials[batch.material]!.water !== null);
  // The middle of each pool's first face, in Source units.
  const middles = pools.map(({ positions }) => [0, 1].map((axis) =>
    map.origin[axis]! + (positions[axis]! + positions[axis + 8]!) / 2 * map.step[axis]!) as [number, number]);
  expect(lights.some(({ reach: [low, high] }) => middles.some(([x, y]) => x >= low[0] && x <= high[0] && y >= low[1] && y <= high[1])))
    .toBe(true);
});
