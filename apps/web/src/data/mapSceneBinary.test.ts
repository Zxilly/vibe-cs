import { readFileSync } from 'node:fs';

import { describe, expect, it } from 'vitest';

import { decodeMapScene } from './mapSceneBinary';
import type { MapBlend } from './vmsc/blends';

interface Manifest {
  position: { origin: unknown; step: unknown };
  textures: { encoding: string; mips: { width: number; height: number; offset: number; length: number }[] }[];
  materials: Record<string, unknown>[];
  batches: Record<string, unknown>[];
  lighting: unknown;
  post: unknown;
  sky: unknown;
  cubes: unknown[];
  backdrop: unknown;
  fog: unknown;
}

const MATERIAL = {
  texture: 0,
  tintMask: 1,
  alpha: 'cutout',
  alphaCutoff: 0.5,
  fog: 'tint',
  opacity: 1,
  twoSided: true,
  keepBackNormals: false,
  transmissive: null,
  uv: [2, 0, 0.25, 0, 1, 0],
  projected: false,
  unlit: false,
  scroll: [0, 0],
  animation: null,
  tintMaskLayers: false,
  selfIllum: null,
  colorAdjust: null,
  colorAdjustClamped: false,
  colorBoost: 1,
  depthWrite: true,
  depthTest: true,
  blend: null,
  water: null,
};

/** An unlit mod2x sheet mixed towards grey before the fog (csgo_unlitgeneric blend mode 3). */
const PREMIXED = { alpha: 'mod2x', alphaCutoff: 0, fog: 'premixed', unlit: true, depthWrite: false, opacity: 1 };

/** Lighting by vertex, which the triangle takes from the tint bytes. */
const LIGHTING = {
  sunDirection: [0, 0, 1],
  sunColor: [3, 2, 1],
  lightmap: null,
  lights: [],
};

const POST = {
  tonemap: { scale: 2, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1, toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 },
  exposure: null,
  bloom: null,
  vignette: null,
  colorCorrection: null,
};

/** One textured triangle; the binary section is laid out by hand. */
function manifest(): Manifest {
  return {
    position: { origin: [-8, -16, 0], step: [0.5, 0.25, 0.125] },
    textures: [
      { encoding: 'bc1', mips: [{ width: 8, height: 8, offset: 0, length: 32 }, { width: 4, height: 4, offset: 32, length: 8 }] },
      { encoding: 'r8', mips: [{ width: 2, height: 2, offset: 40, length: 4 }] },
    ],
    materials: [{ ...MATERIAL }],
    batches: [{ material: 0, overlay: true, order: 3, vertexCount: 3, indexCount: 3, uvOrigin: [0, -1], uvStep: [0.001, 0.002],
      positions: 44, uvs: 68, uvs2: null, tints: 80, paint: null, colors: null, lightmapUvs: null, light: 80, shadows: null, backLight: null,
      indices: 92 }],
    lighting: structuredClone(LIGHTING),
    post: structuredClone(POST),
    sky: null,
    cubes: [],
    backdrop: null,
    fog: { gradient: null, cubemap: null },
  };
}

const BINARY_BYTES = 100;

function scene(change: (value: Manifest) => void = () => undefined, magic = 'VMSC', version = 8): ArrayBuffer {
  const value = manifest();
  change(value);
  const text = JSON.stringify(value);
  const json = new TextEncoder().encode(text.padEnd(Math.ceil(text.length / 4) * 4, ' '));
  const output = new Uint8Array(16 + json.length + BINARY_BYTES);
  output.set(new TextEncoder().encode(magic));
  output.set(json, 16);
  const header = new DataView(output.buffer);
  header.setUint32(4, version, true);
  header.setUint32(8, json.length, true);
  const binary = new DataView(output.buffer, 16 + json.length);
  // Each fourth word holds two octahedral normal bytes: (0, 0), (127, 0) and (-127, 127).
  [1, 2, 3, 0, 4, 5, 6, 127, 7, 8, 65_535, 0x7f81].forEach((q, index) => binary.setUint16(44 + index * 2, q, true));
  [0, 1, 2, 3, 4, 5].forEach((q, index) => binary.setUint16(68 + index * 2, q, true));
  [255, 128, 0, 64].forEach((byte, index) => binary.setUint8(80 + index, byte));
  [0, 1, 2].forEach((vertex, index) => binary.setUint16(92 + index * 2, vertex, true));
  return output.buffer;
}

describe('VMSC map scene', () => {
  it('builds every array as a view onto the received buffer', () => {
    const buffer = scene();
    const map = decodeMapScene(buffer);
    expect(map.origin).toEqual([-8, -16, 0]);
    expect(map.step).toEqual([0.5, 0.25, 0.125]);
    expect(map.materials).toEqual([MATERIAL]);
    expect([map.sky, map.backdrop, map.cubes, map.fog]).toEqual([null, null, [], { gradient: null, cubemap: null }]);
    const batch = map.batches[0]!;
    expect(batch).toMatchObject({ material: 0, overlay: true, order: 3, uvOrigin: [0, -1], uvStep: [0.001, 0.002] });
    expect(Array.from(batch.positions)).toEqual([1, 2, 3, 0, 4, 5, 6, 127, 7, 8, 65_535, 0x7f81]);
    expect(Array.from(batch.uvs)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(Array.from(batch.tints!.slice(0, 4))).toEqual([255, 128, 0, 64]);
    expect(batch.tints).toHaveLength(12);
    expect(Array.from(batch.indices)).toEqual([0, 1, 2]);
    expect(map.textures.map((texture) => [texture.encoding, texture.mips.map((mip) => mip.data.length)])).toEqual([['bc1', [32, 8]], ['r8', [4]]]);
    for (const view of [batch.positions, batch.uvs, batch.tints!, batch.indices, map.textures[0]!.mips[0]!.data]) {
      expect(view.buffer).toBe(buffer);
    }
  });

  it('accepts an untinted batch of an untextured material', () => {
    const map = decodeMapScene(scene((value) => {
      value.materials[0] = { ...value.materials[0], texture: null, tintMask: null };
      value.batches[0]!['tints'] = null;
    }));
    expect(map.materials[0]).toMatchObject({ texture: null, tintMask: null });
    expect(map.batches[0]!.tints).toBeNull();
  });

  it('accepts the light off the back of a two-sided probe-lit batch, and a premixed sheet without opacity', () => {
    const map = decodeMapScene(scene((value) => { value.batches[0]!['backLight'] = value.batches[0]!['light']; }));
    expect(Array.from(map.batches[0]!.backLight!.slice(0, 4))).toEqual([255, 128, 0, 64]);
    expect(decodeMapScene(scene((value) => { Object.assign(value.materials[0]!, PREMIXED); value.batches[0]!['light'] = null; }))
      .materials[0]).toMatchObject(PREMIXED);
  });

  it('accepts a batch lit by vertex, and none on an unlit material', () => {
    const map = decodeMapScene(scene());
    expect(map.lighting).toEqual(LIGHTING);
    expect(map.post).toEqual(POST);
    expect(Array.from(map.batches[0]!.light!.slice(0, 4))).toEqual([255, 128, 0, 64]);
    expect(decodeMapScene(scene((value) => {
      value.materials[0]!['unlit'] = true;
      value.batches[0]!['light'] = null;
    })).batches[0]!.light).toBeNull();
  });

  it.each<[string, (value: Manifest) => void]>([
    ['a view past the end', (value) => { value.batches[0]!['indices'] = 104; }],
    ['an unaligned view', (value) => { value.batches[0]!['positions'] = 46; }],
    ['positions of three words a vertex', (value) => { value.batches[0]!['positions'] = 88; }],
    ['a mip past the end', (value) => { value.textures[1]!.mips[0]!.offset = BINARY_BYTES; }],
    ['a short mip', (value) => { value.textures[0]!.mips[1]!.length = 4; }],
    ['a texture without mips', (value) => { value.textures[1]!.mips = []; }],
    ['an unknown encoding', (value) => { value.textures[0]!.encoding = 'astc'; }],
    ['an unknown alpha mode', (value) => { value.materials[0]!['alpha'] = 'screen'; }],
    ['an unknown fog mode', (value) => { value.materials[0]!['fog'] = 'volumetric'; }],
    ['glass fog on a cutout', (value) => { value.materials[0]!['fog'] = 'glass'; }],
    ['mod2x fog on a cutout', (value) => { value.materials[0]!['fog'] = 'mod2x'; }],
    ['faded fog on a cutout', (value) => { value.materials[0]!['fog'] = 'fade'; }],
    ['premixed fog on a cutout', (value) => { value.materials[0]!['fog'] = 'premixed'; }],
    ['a premixed sheet with an opacity', (value) => {
      Object.assign(value.materials[0]!, PREMIXED, { opacity: 0.5 });
      value.batches[0]!['light'] = null;
    }],
    ['a clamped colour adjustment without one', (value) => { value.materials[0]!['colorAdjustClamped'] = true; }],
    ['light off the back of a batch that keeps its back normals', (value) => {
      value.materials[0]!['keepBackNormals'] = true;
      value.batches[0]!['backLight'] = value.batches[0]!['light'];
    }],
    ['a missing material member', (value) => { delete value.materials[0]!['opacity']; }],
    ['a colour texture out of range', (value) => { value.materials[0]!['texture'] = 2; }],
    ['a mask used as colour', (value) => { value.materials[0]!['texture'] = 1; }],
    ['a colour used as mask', (value) => { value.materials[0]!['tintMask'] = 0; }],
    ['a material out of range', (value) => { value.batches[0]!['material'] = 1; }],
    ['no vertices', (value) => { value.batches[0]!['vertexCount'] = 0; }],
    ['the restart index as a vertex', (value) => { value.batches[0]!['vertexCount'] = 65_536; }],
    ['a partial triangle', (value) => { value.batches[0]!['indexCount'] = 2; }],
    ['no indices', (value) => { value.batches[0]!['indexCount'] = 0; }],
    ['an index outside its batch', (value) => { value.batches[0]!['vertexCount'] = 2; }],
    ['a flat position grid', (value) => { value.position.step = [0.5, 0, 0.125]; }],
    ['a non-numeric origin', (value) => { value.position.origin = [0, null, 0]; }],
    ['a left out optional member', (value) => { delete value.batches[0]!['paint']; }],
    ['no lighting', (value) => { value.lighting = null; value.batches[0]!['light'] = null; }],
    ['a lit batch without light', (value) => { value.batches[0]!['light'] = null; }],
    ['light on an unlit material', (value) => { value.materials[0]!['unlit'] = true; }],
    ['lightmap coordinates without a lightmap', (value) => { value.batches[0]!['lightmapUvs'] = 80; }],
    ['lightmap coordinates without probe light', (value) => { value.batches[0]!['light'] = null; value.batches[0]!['lightmapUvs'] = 80; }],
    ['a light view past the end', (value) => { value.batches[0]!['light'] = 100; }],
    ['a second set past the end', (value) => { value.batches[0]!['uvs2'] = { origin: [0, 0], step: [1, 1], offset: 104 }; }],
    ['a paint view past the end', (value) => { value.batches[0]!['paint'] = 100; }],
    ['kept back normals on a one-sided material', (value) => { value.materials[0]!['keepBackNormals'] = true; value.materials[0]!['twoSided'] = false; }],
  ])('rejects %s', (_, change) => {
    expect(() => decodeMapScene(scene(change))).toThrow('无法读取地图文件');
  });

  it('keeps the failed check as the cause', () => {
    expect(() => decodeMapScene(scene(undefined, 'VMSC', 1))).toThrow(expect.objectContaining({ cause: new Error('Invalid VMSC') }));
  });

  it('rejects another magic or version and every truncation', () => {
    expect(() => decodeMapScene(scene(undefined, 'VMAP'))).toThrow('无法读取地图文件');
    expect(() => decodeMapScene(scene(undefined, 'VMSC', 1))).toThrow('无法读取地图文件');
    const whole = scene();
    // The last two bytes are alignment padding that no view covers.
    for (let length = 0; length < whole.byteLength - 2; length += 1) expect(() => decodeMapScene(whole.slice(0, length))).toThrow('无法读取地图文件');
    const oversized = scene();
    new DataView(oversized).setUint32(8, 0xfffffffc, true);
    expect(() => decodeMapScene(oversized)).toThrow('无法读取地图文件');
  });

  describe('the golden artifact written by the Rust encoder', () => {
    const path = new URL('../../../../crates/source-assets/tests/fixtures/map_scene.vmsc', import.meta.url);
    const golden = () => Uint8Array.from(readFileSync(path)).buffer;

    /** Reaches any member of the manifest JSON, and may leave it in any shape. */
    // oxlint-disable-next-line typescript/no-explicit-any -- the edits write invalid shapes on purpose.
    type Edit = (value: any) => void;

    /** The golden artifact with its manifest edited; the binary section is untouched. */
    function edited(change: Edit): ArrayBuffer {
      const source = new Uint8Array(golden());
      const length = new DataView(source.buffer).getUint32(8, true);
      const value = JSON.parse(new TextDecoder().decode(source.subarray(16, 16 + length))) as unknown;
      change(value);
      const text = JSON.stringify(value);
      const json = new TextEncoder().encode(text.padEnd(Math.ceil(text.length / 4) * 4, ' '));
      const output = new Uint8Array(source.length - length + json.length);
      output.set(source.subarray(0, 16));
      output.set(json, 16);
      output.set(source.subarray(16 + length), 16 + json.length);
      new DataView(output.buffer).setUint32(8, json.length, true);
      return output.buffer;
    }

    /** Each edit turns the decodable artifact into a rejected one. */
    function rejects(cases: readonly [string, Edit][]) {
      it.each(cases)('is rejected with %s', (_, change) => {
        expect(() => decodeMapScene(edited(() => undefined))).not.toThrow();
        expect(() => decodeMapScene(edited(change))).toThrow('无法读取地图文件');
      });
    }

    it('decodes the geometry and materials', () => {
      const map = decodeMapScene(golden());
      const [cutout, untextured] = map.materials;
      expect(cutout).toMatchObject({ alpha: 'cutout', alphaCutoff: 0.5, twoSided: true, keepBackNormals: true, uv: [2, 0, 0.25, 0, 1, 0], projected: false, unlit: false });
      expect(map.textures[cutout!.texture!]).toMatchObject({ encoding: 'rgba8', mips: [{ width: 4, height: 4 }, { width: 2, height: 2 }] });
      expect(map.textures[cutout!.tintMask!]!.encoding).toBe('r8');
      expect(untextured).toMatchObject({ texture: null, tintMask: null, alpha: 'opaque', blend: null, water: null, animation: null });
      expect(map.batches.map((batch) => [batch.material, batch.overlay, batch.order, batch.tints !== null])).toEqual([
        [0, false, 0, true], [1, false, 0, false], [1, true, 2, true], [2, false, 0, true],
        [3, false, 0, true], [4, false, 0, true], [5, false, 0, false], [6, false, 0, false], [7, false, 0, true], [8, false, 0, false],
      ]);
      for (const batch of [...map.batches, ...map.sky!.batches]) {
        expect(batch.indices.every((index) => index < batch.positions.length / 4)).toBe(true);
      }
      // Axes stay exact; the lower half folds over the corners of the upper one. The fourth position word holds them.
      const normals = map.batches[0]!.positions.filter((_, index) => index % 4 === 3);
      expect(Array.from(new Int8Array(normals.buffer))).toEqual([-127, 0, -73, -54, -127, 73, -83, 92, 127, 127]);
    });

    it('decodes the blends, water and animation', () => {
      const map = decodeMapScene(golden());
      const [, , height, mask, decal, water, flame, single, projected] = map.materials;
      expect(height!.blend).toMatchObject({ kind: 'height', newBlending: true, colorTint: [1, 0.5, 0.25], modelTintAmount: 0.75, softnessAtRange: 1 });
      const blend = height!.blend as Extract<MapBlend, { kind: 'height' }>;
      expect(blend.layers.map((layer) => [layer.uvSet, layer.vertexColorMode, layer.correct !== null, layer.facing !== null, layer.heightLodBias]))
        .toEqual([[1, 0, false, false, 0], [2, 1, true, false, 2], [0, 2, false, true, 0]]);
      expect(blend.layers.map((layer) => layer.effects?.border.mode ?? null)).toEqual([null, 'colorize', null]);
      expect(blend.layers[1]!.effects?.bevel).toMatchObject({ strength: -0.5 });
      const environment = single!.blend as Extract<MapBlend, { kind: 'height' }>;
      expect([environment.layers.length, environment.overlay, environment.layers[0].uv]).toEqual([1, null, [0, -1, 0.5, 1, 0, 0]]);
      expect(projected).toMatchObject({ projected: true, uv: [0.5, 0, 0, 0, 0.5, 0], blend: null, alpha: 'blend', fog: 'glass', depthWrite: false });
      expect(blend.layers[0].texture).toBe(height!.texture);
      expect(blend.overlay).toMatchObject({ uvSet: 2, layerStrength: [1, 0.5, 0], maskStrength: [0, 1, -1], darkness: 0.5 });
      expect(mask!.blend).toMatchObject({ kind: 'mask', layer2Uv: [0, -1, 0.5, 1, 0, 0],
        mask: { channel: 'r', softness: { source: 'paintAlpha' }, border: { offset: 0.125, tint: [0.25, 0.5, 0.25] } } });
      const maskTexture = (mask!.blend as { mask: { texture: number } }).mask.texture;
      expect(map.textures[maskTexture]!.encoding).toBe('bc4');
      expect(decal!.blend).toMatchObject({ kind: 'decal', multiply: true });
      expect(water).toMatchObject({ texture: null, alpha: 'blend',
        water: { iterations: 3, depth: 24, debrisScale: 256, specularPower: 300, bloomBoostStrength: 100, bloomBoostThreshold: 0.75 } });
      expect(flame).toMatchObject({ unlit: true, alpha: 'additive', fog: 'fade', scroll: [0.5, 0], animation: { grid: [2, 2], frames: 3, offsetSeconds: 0 } });
      expect(map.materials.filter(({ fog }) => fog === 'tint')).toHaveLength(map.materials.length - 2);

      const blended = map.batches[3]!;
      expect(Array.from(blended.uvs2!.data)).toHaveLength(8);
      expect(blended.uvs2).toMatchObject({ origin: [0, 0] });
      expect(Array.from(blended.paint!.slice(8, 12))).toEqual([255, 255, 0, 64]);
      expect(Array.from(blended.colors!.slice(8, 12))).toEqual([200, 120, 80, 255]);
    });

    it('decodes layer tints, self illumination, colour adjustment, boost and depth state', () => {
      const map = decodeMapScene(golden());
      const [grate, , , mask, decal, water, flame, , projected] = map.materials;
      expect([mask!.tintMaskLayers, map.textures[mask!.tintMask!]!.encoding]).toEqual([true, 'bc5']);
      expect(decal!.selfIllum).toEqual({ mask: 5, scale: [4, 3, 2], albedoFactor: 0.5, scroll: [0.25, 0] });
      expect(map.textures[decal!.selfIllum!.mask]!.encoding).toBe('rgba8');
      expect(projected!.colorAdjust).toEqual([1.25, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0.75, 0.0625]);
      expect(flame).toMatchObject({ colorBoost: 2.5, depthWrite: false, depthTest: false });
      expect([grate!.depthWrite, water!.depthWrite, water!.depthTest]).toEqual([true, false, true]);
      // Faded to a half, squared when baked.
      expect(Array.from(map.batches[5]!.tints!.slice(0, 4))).toEqual([255, 255, 255, 64]);
    });

    describe('material members', () => {
      rejects([
        ['layer tints without a tint mask', (value) => { value.materials[3].tintMask = null; }],
        ['layer tints without a mask blend', (value) => { value.materials[0].tintMask = 6; value.materials[0].tintMaskLayers = true; }],
        ['a self illumination mask that is not colour', (value) => { value.materials[4].selfIllum.mask = 6; }],
        ['self illumination on an unlit material', (value) => { value.materials[4].unlit = true; }],
        ['a negative self illumination', (value) => { value.materials[4].selfIllum.scale[1] = -1; }],
        ['self illumination on a mask blend', (value) => { value.materials[3].selfIllum = value.materials[4].selfIllum; }],
        ['a colour adjustment of a blend', (value) => { value.materials[4].colorAdjust = value.materials[8].colorAdjust; }],
        ['a short colour adjustment', (value) => { value.materials[8].colorAdjust.length = 9; }],
        ['an opaque material that writes no depth', (value) => { value.materials[0].depthWrite = false; }],
        ['a negative colour boost', (value) => { value.materials[6].colorBoost = -1; }],
        ['a missing depth test', (value) => { delete value.materials[6].depthTest; }],
      ]);
    });

    it('decodes a lone height layer and a projected surface', () => {
      const map = decodeMapScene(edited((value) => {
        value.materials[2].blend.layers.length = 1;
        value.materials[2].blend.overlay = null;
      }));
      const blend = map.materials[2]!.blend as Extract<MapBlend, { kind: 'height' }>;
      expect(blend.layers.map((layer) => layer.uvSet)).toEqual([1]);
      expect(decodeMapScene(edited((value) => { value.materials[1].projected = true; })).materials[1]!.projected).toBe(true);
    });

    it('decodes a height blend of two layers', () => {
      const map = decodeMapScene(edited((value) => { value.materials[2].blend.layers.length = 2; }));
      const blend = map.materials[2]!.blend as Extract<MapBlend, { kind: 'height' }>;
      expect(blend.layers.map((layer) => layer.uvSet)).toEqual([1, 2]);
    });

    it('decodes the lighting, the 3D skybox, the cubes and the fog', () => {
      const buffer = golden();
      const map = decodeMapScene(buffer);
      const lighting = map.lighting;
      expect(lighting.sunColor).toEqual([3, 2.25, 1.375]);
      expect(lighting.lightmap).toMatchObject({ uvScale: [1.25, 1.25], sunChannel: 0 });
      expect([lighting.lightmap!.irradiance, lighting.lightmap!.shadow].map((index) => [map.textures[index]!.encoding, map.textures[index]!.mips[0]!.data.length]))
        .toEqual([['bc6h', 64], ['bc5', 64]]);
      // map_scene/tests.rs fixture_lights: a sheared barn in shadow channel 1 and an omni2 box without shadows.
      expect(lighting.lights.map((light) => [light.position[3], light.channel, light.edge])).toEqual([[0, 1, [0.75, 0.75, 0.25]], [1, null, [1, 1, 0]]]);
      expect(lighting.lights[1]).toMatchObject({ reach: [[28, -36, -52], [228, 164, 148]], segment: [0, 8, 0], distanceFade: [10, -0.05] });
      expect(map.batches.map((batch) => batch.shadows !== null)).toEqual([false, false, false, false, false, false, false, false, true, false]);
      expect(Array.from(map.batches[8]!.shadows!.slice(12, 16))).toEqual([0, 0, 128, 255]);
      // The grate lets the light behind it through in its own colour, darkened, with the probes' light off its back.
      expect(map.materials[0]!.transmissive).toEqual({ texture: 0, colorAdjust: [0.5, 0, 0, 0, 0, 0.5, 0, 0, 0, 0, 0.5, 0] });
      expect(map.batches.map((batch) => batch.backLight !== null)).toEqual([true, false, false, false, false, false, false, false, false, false]);
      expect(Array.from(map.batches[0]!.backLight!.slice(0, 4))).toEqual([40, 50, 60, 0]);
      expect(Array.from(map.batches[1]!.lightmapUvs!)).toEqual([0, 0, 52_428, 0, 52_428, 52_428, 0, 52_428]);
      expect(map.batches.map((batch) => [batch.lightmapUvs !== null, batch.light !== null])).toEqual([
        [false, true], [true, true], [false, true], [true, true], [false, true], [false, true], [false, true], [false, false],
        [false, true], [false, true],
      ]);
      const sky = map.sky!;
      expect(sky).toMatchObject({ reference: [0, 0, 4], camera: { origin: [8, -8, 2], scale: 16 }, origin: [-512, 512, 0] });
      expect(sky.batches.map((batch) => [batch.material, batch.light !== null, batch.lightmapUvs])).toEqual([[1, true, null]]);
      // The skybox's own gradient fog.
      expect(sky.gradient).toMatchObject({ start: 100, end: 2000, heightExponent: 0, color: [0.25, 0.5, 0.75] });
      // The environment map that the pool reflects first, then the sky cube, then the fog's BC1 cube.
      expect(map.cubes.map((cube) => [cube.encoding, cube.sourceSize, cube.size, cube.mips.map((mip) => mip.length)])).toEqual([
        ['bc6h', 16, 4, [96]], ['bc6h', 32, 8, [384, 96]], ['bc1', 4, 4, [48]],
      ]);
      expect(map.backdrop).toEqual({ cube: 1, intensity: [1, 0.875, 0.75], yaw: 146.25 });
      expect(map.fog.gradient).toEqual({ start: 64, end: 4096, exponent: 1.5, heightStart: -128, heightEnd: 512, heightExponent: 2,
        color: [0.5, 0.625, 0.75], opacity: 0.75 });
      expect(map.fog.cubemap).toEqual({ start: 256, end: 8192, exponent: 2, heightStart: 1024, heightEnd: -256, heightExponent: 1,
        lodBias: 0.5, opacity: 0.875, brightness: 1.5, yaw: 90, cube: 2 });
      expect(map.materials[5]!.water).toMatchObject({ reflectionType: 1, environmentBrightness: 1.5, glossiness: 0.75,
        simpleSkyReflection: [0.25, 0.5, 0.75], capture: { cube: 0, origin: [160, 96, 0], mins: [-64, -64, -16], maxs: [64, 64, 128],
          rotation: [[0, 1, 0], [-1, 0, 0], [0, 0, 1]], normalization: [0, 0, 0.125, 0.5] } });
      for (const view of [sky.batches[0]!.light!, map.batches[1]!.lightmapUvs!, map.batches[3]!.uvs2!.data, ...map.cubes.map((cube) => cube.mips[0]!)]) {
        expect(view.buffer).toBe(buffer);
      }
    });

    describe('lighting', () => {
      rejects([
        ['a lightmap of the wrong encoding', (value) => { value.lighting.lightmap.irradiance = 0; }],
        ['a shadow that is not BC4, BC5 or BC7', (value) => { value.lighting.lightmap.shadow = 11; }],
        ['a sun channel the shadows lack', (value) => { value.lighting.lightmap.sunChannel = 2; }],
        ['a light of negative colour', (value) => { value.lighting.lights[0].color[1] = -1; }],
        ['a light channel past the fourth', (value) => { value.lighting.lights[1].channel = 4; }],
        ['a light whose position falls off negatively', (value) => { value.lighting.lights[1].position[3] = -1; }],
        ['a light frustum of three rows', (value) => { value.lighting.lights[0].frustum.pop(); }],
        ['shadows beside lightmap coordinates', (value) => { value.batches[1].shadows = value.batches[8].shadows; }],
        ['shadows on an unlit batch', (value) => { value.batches[7].shadows = value.batches[8].shadows; }],
        ['an unlit transmissive material', (value) => { value.materials[6].transmissive = value.materials[0].transmissive; }],
        ['light off the back of a one-sided opaque batch', (value) => { value.batches[2].backLight = value.batches[0].backLight; }],
        ['light from behind a lightmapped batch', (value) => { value.batches[1].backLight = value.batches[0].backLight; }],
        ['a transmissive colour that is a mask', (value) => { value.materials[0].transmissive.texture = 1; }],
        ['an adjusted albedo through a transmissive surface', (value) => { value.materials[0].transmissive.texture = null; }],
        ['a transmissive height blend', (value) => { value.materials[2].transmissive = value.materials[0].transmissive; }],
        ['a lightmap with two levels', (value) => { value.textures[11].mips.push(value.textures[11].mips[0]); }],
        ['the irradiance as a colour', (value) => { value.materials[0].texture = 11; }],
        ['the shadow as a colour', (value) => { value.materials[0].texture = 12; }],
        ['the irradiance as a mask', (value) => { value.materials[0].tintMask = 11; }],
        ['lightmap coordinates in the sky', (value) => { value.sky.batches[0].lightmapUvs = 0; }],
        ['a lightmapped batch without probe light', (value) => { value.batches[1].light = null; }],
      ]);
    });

    describe('blends', () => {
      rejects([
        ['a layer texture out of range', (value) => { value.materials[2].blend.layers[1].texture = 99; }],
        ['a mask as a height', (value) => { value.materials[2].blend.layers[0].height = 1; }],
        ['a single layer with an overlay', (value) => { value.materials[2].blend.layers.length = 1; }],
        ['seam effects on layer 1', (value) => { value.materials[2].blend.layers[0].effects = value.materials[2].blend.layers[1].effects; }],
        ['an unknown border mode', (value) => { value.materials[2].blend.layers[1].effects.border.mode = 'screen'; }],
        ['a negative height level bias', (value) => { value.materials[2].blend.layers[1].heightLodBias = -1; }],
        ['a projected blend', (value) => { value.materials[2].projected = true; }],
        ['projected water', (value) => { value.materials[5].projected = true; }],
        ['four layers', (value) => { value.materials[2].blend.layers.push(value.materials[2].blend.layers[0]); }],
        ['an unknown coordinate set', (value) => { value.materials[2].blend.layers[0].uvSet = 3; }],
        ['an unknown vertex colour mode', (value) => { value.materials[2].blend.layers[0].vertexColorMode = 3; }],
        ['a short colour matrix', (value) => { value.materials[2].blend.layers[0].tinted.length = 9; }],
        ['another colour than layer 1', (value) => { value.materials[2].texture = 4; }],
        ['a tint mask on a height blend', (value) => { value.materials[2].tintMask = 1; }],
        ['an unknown blend kind', (value) => { value.materials[3].blend.kind = 'screen'; }],
        ['an unknown softness source', (value) => { value.materials[3].blend.mask.softness = { source: 'noise' }; }],
        ['a decal texture out of range', (value) => { value.materials[4].blend.texture = 99; }],
      ]);
    });

    describe('water', () => {
      rejects([
        ['water without waves', (value) => { value.materials[5].water.waves = null; }],
        ['five wave octaves', (value) => { value.materials[5].water.iterations = 5; }],
        ['a missing water number', (value) => { delete value.materials[5].water.reflectance; }],
        ['water that also blends layers', (value) => { value.materials[5].blend = value.materials[4].blend; }],
        ['an unknown reflection type', (value) => { value.materials[5].water.reflectionType = 3; }],
        ['a flat reflection with an environment map', (value) => { value.materials[5].water.reflectionType = 0; }],
        ['a capture of no cube', (value) => { value.materials[5].water.capture.cube = 3; }],
        ['a capture box without volume', (value) => { value.materials[5].water.capture.mins[2] = 128; }],
        ['a short normalization', (value) => { value.materials[5].water.capture.normalization.length = 3; }],
      ]);
    });

    describe('animation', () => {
      rejects([
        ['more frames than cells', (value) => { value.materials[6].animation.frames = 5; }],
        ['a fractional grid', (value) => { value.materials[6].animation.grid = [1.5, 2]; }],
        ['a still frame time', (value) => { value.materials[6].animation.frameSeconds = 0; }],
      ]);
    });

    it('decodes the eye adaptation, tone curve, bloom, vignette and colour correction table', () => {
      const buffer = golden();
      const { post } = decodeMapScene(buffer);
      expect(post.tonemap.scale).toBe(2.25);
      // An inverted range stays as authored.
      expect(post.exposure).toEqual({ min: 1, max: 0.85, compensation: 2 });
      expect(post.vignette).toEqual({ center: [0.25, 0], radius: 0.5, feather: 1, exponent: 2, scale: 0.5, tint: [1, 0.5, 0.25] });
      expect(post.bloom).toEqual({
        strengths: [0.25, 0.125, 0], threshold: 1, thresholdWidth: 1.5,
        blurTints: [[0.2, 0.2, 0.2], [0.2, 0.2, 0.2], [0.2, 0.15, 0.1], [0.2, 0.2, 0.2], [0.25, 0.25, 0.25]],
      });
      const { size, texels } = post.colorCorrection!;
      expect([size, texels.length, texels.buffer]).toEqual([2, 32, buffer]);
      // Red fastest: the second texel is the red corner, the last white.
      expect(Array.from(texels.subarray(4, 8))).toEqual([240, 16, 16, 255]);
      expect(Array.from(texels.subarray(28))).toEqual([240, 240, 240, 255]);
    });

    describe('post processing', () => {
      rejects([
        ['a left out post record', (value) => { delete value.post; }],
        ['a missing tone curve number', (value) => { delete value.post.tonemap.white; }],
        ['a left out exposure', (value) => { delete value.post.exposure; }],
        ['an exposure of zero', (value) => { value.post.exposure.min = 0; }],
        ['a negative compensation', (value) => { value.post.exposure.compensation = -1; }],
        ['a vignette without a radius', (value) => { value.post.vignette.radius = 0; }],
        ['a vignette without a feather', (value) => { value.post.vignette.feather = 0; }],
        ['a vignette that brightens', (value) => { value.post.vignette.scale = 1; }],
        ['a vignette of no norm', (value) => { value.post.vignette.exponent = 0; }],
        ['a short vignette centre', (value) => { value.post.vignette.center.length = 1; }],
        ['a threshold that does not fade in', (value) => { value.post.bloom.thresholdWidth = 0; }],
        ['bloom that does not show', (value) => { value.post.bloom.strengths = [5e-6, 0, 0]; }],
        ['four blur tints', (value) => { value.post.bloom.blurTints.length = 4; }],
        ['a short strength', (value) => { value.post.bloom.strengths.length = 2; }],
        ['a table of one texel', (value) => { value.post.colorCorrection.size = 1; }],
        ['a table too large', (value) => { value.post.colorCorrection.size = 65; }],
        ['a table past the end', (value) => { value.post.colorCorrection.size = 64; }],
        ['an unaligned table', (value) => { value.post.colorCorrection.offset += 2; }],
      ]);
    });

    describe('sky and backdrop', () => {
      rejects([
        ['a flat sky camera', (value) => { value.sky.camera.scale = 0; }],
        ['a flat sky grid', (value) => { value.sky.position.step = [1, 0, 1]; }],
        ['a large sky cube', (value) => { value.cubes[1].size = 1024; }],
        ['a short sky level', (value) => { value.cubes[1].mips[0].length = 368; }],
        ['a sky cube without levels', (value) => { value.cubes[1].mips = []; }],
        ['a level smaller than a texel', (value) => { value.cubes[1].size = 1; value.cubes[1].mips[0].length = 96; }],
        ['a BC1 level of BC6H blocks', (value) => { value.cubes[2].mips[0].length = 96; }],
        ['a cube of another encoding', (value) => { value.cubes[2].encoding = 'bc7'; }],
        ['a cube larger than its source', (value) => { value.cubes[1].sourceSize = 4; }],
        ['a backdrop of no cube', (value) => { value.backdrop.cube = 3; }],
        ['a left out sky', (value) => { delete value.sky; }],
      ]);
    });

    describe('fog', () => {
      rejects([
        ['a gradient fog that ends where it starts', (value) => { value.fog.gradient.end = 64; }],
        ['a gradient fog past full opacity', (value) => { value.fog.gradient.opacity = 1.5; }],
        ['a negative fog colour', (value) => { value.fog.gradient.color[0] = -1; }],
        ['a broken skybox gradient', (value) => { value.sky.gradient.exponent = -1; }],
        ['a cubemap fog of no cube', (value) => { value.fog.cubemap.cube = 3; }],
        ['a negative cubemap fog brightness', (value) => { value.fog.cubemap.brightness = -1; }],
        ['a cubemap fog without a level bias', (value) => { delete value.fog.cubemap.lodBias; }],
        ['a left out fog', (value) => { delete value.fog; }],
      ]);
    });
  });
});
