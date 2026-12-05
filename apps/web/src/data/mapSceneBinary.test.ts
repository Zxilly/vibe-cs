import { readFileSync } from 'node:fs';

import { describe, expect, it } from 'vitest';

import { decodeMapLightProbes, decodeMapScene, type MapBlend, type MapDetail } from './mapSceneBinary';

interface Manifest {
  position: { origin: unknown; step: unknown };
  textures: { encoding: string; mips: { width: number; height: number; offset: number; length: number }[] }[];
  materials: Record<string, unknown>[];
  batches: Record<string, unknown>[];
  dynamic_props: Record<string, unknown>[];
  lighting: unknown;
  actor_lighting: unknown;
  environment_brdf: unknown;
  has_light_probes: boolean;
  sky: unknown;
  backdrop: unknown;
  baked_local_lights: unknown[];
  foliage_volumes: unknown[];
  ambient: unknown;
}

const MATERIAL = {
  texture: 0, tintMask: 1, alpha: 'cutout', alphaCutoff: 0.5, alphaCutoffs: [], opacity: 1, twoSided: true, uvScale: [2, 1], uvOffset: [0.25, 0],
  unlit: false, scroll: [0, 0], animation: null, blend: null, water: null, surfaceLayers: [],
  response: { effects: { selfIllum: null, foliage: null, waterFoamCaustics: null }, metalness: 0, reflectance: null, metalnessTexture: false, glass: null, parallax: null, detail: [], waterRefractionLimit: null },
};

/** Lighting by vertex, which the triangle takes from the tint bytes. */
const LIGHTING = {
  sunDirection: [0, 0, 1], sunColor: [3, 2, 1], lightmap: null, bloom: null, colorCorrection: null,
  localIbl: null, fog: { gradient: null, cubemap: null },
  exposure: { enabled: true, min: 0.7, max: 1.8, speedUp: 1.25, speedDown: 2, biasScale: 2, compensation: 1, metering: null },
  tonemap: { scale: 2, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1, toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 },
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
    batches: [{ material: 0, overlay: true, order: 3, vertexCount: 3, indexCount: 3, sections: [], uvOrigin: [0, -1], uvStep: [0.001, 0.002],
      positions: 44, uvs: 64, uvs2: null, tints: 76, paint: null, colors: null, lightmapUvs: null, light: 76, indices: 88 }],
    dynamic_props: [],
    lighting: structuredClone(LIGHTING),
    actor_lighting: null, environment_brdf: null,
    has_light_probes: false,
    sky: null,
    backdrop: null,
    baked_local_lights: [], foliage_volumes: [], ambient: { emitters: [], ropes: [], wind: null },
  };
}

const BINARY_BYTES = 96;

function scene(change: (value: Manifest) => void = () => undefined, magic = 'VMSC', version = 13, extra = 0): ArrayBuffer {
  const value = manifest();
  change(value);
  const text = JSON.stringify(value);
  const json = new TextEncoder().encode(text.padEnd(Math.ceil(text.length / 4) * 4, ' '));
  const indices = value.batches[0]?.['indexCount'] === 6 ? [0, 1, 2, 0, 1, 2] : [0, 1, 2];
  const binaryBytes = indices.length === 6 ? 100 : BINARY_BYTES;
  const output = new Uint8Array(16 + json.length + binaryBytes + extra);
  output.set(new TextEncoder().encode(magic));
  output.set(json, 16);
  const header = new DataView(output.buffer);
  header.setUint32(4, version, true);
  header.setUint32(8, json.length, true);
  const binary = new DataView(output.buffer, 16 + json.length);
  [1, 2, 3, 4, 5, 6, 7, 8, 65_535].forEach((q, index) => binary.setUint16(44 + index * 2, q, true));
  [0, 1, 2, 3, 4, 5].forEach((q, index) => binary.setUint16(64 + index * 2, q, true));
  [255, 128, 0, 64].forEach((byte, index) => binary.setUint8(76 + index, byte));
  indices.forEach((vertex, index) => binary.setUint16(88 + index * 2, vertex, true));
  return output.buffer;
}

describe('VMSC map scene', () => {
  it('reads the optional two-byte normal stream and validates its binary bounds', () => {
    expect(decodeMapScene(scene()).batches[0]?.normals).toBeNull();
    const data = scene((manifest) => { manifest.batches[0]!['normals'] = BINARY_BYTES; }, 'VMSC', 13, 8);
    new Uint8Array(data).set([254, 254, 255, 255, 191, 127], data.byteLength - 8);
    expect([...decodeMapScene(data).batches[0]!.normals!]).toEqual([254, 254, 255, 255, 191, 127]);
    expect(() => decodeMapScene(data.slice(0, -3))).toThrow('地图文件无效');
  });

  it('reads directional blocks, valid probe slices and fog', () => {
    const make = (slice: number, directionalWidth = 4) => scene((manifest) => {
      const mips = [128, 16512, 20608, 21632];
      const probe = {
        slice, origin: [9, 11, 13], rows: [[0, 1, 0], [-1, 0, 0], [0, 0, 1]],
        mins: [-20, -10, -5], maxs: [30, 11, 3], projectionMins: [-18, -9, -4], projectionMaxs: [29, 10, 2],
        edgeFade: [3, 4, 2], priority: 2,
      };
      manifest.textures.push(
        { encoding: 'bc6h', mips: [{ width: 4, height: 4, offset: 96, length: 16 }] },
        { encoding: 'bc4', mips: [{ width: 4, height: 4, offset: 112, length: 8 }] },
        { encoding: 'bc1', mips: [{ width: directionalWidth, height: 4, offset: 120, length: 8 }] },
      );
      const gradient = { enabled: true, start: 100, end: 1_000, maxOpacity: 0.7, color: [0.2, 0.3, 0.4],
        height: [20, 200, 2], exponent: 1.6, lod: 0 };
      manifest.lighting = { ...LIGHTING, lightmap: { irradiance: 2, shadow: 3, directional: 4, shadowMask: [1, 0, 0, 0], uvScale: [1, 1] },
        localIbl: { slices: 1, probes: [probe], mips }, fog: { gradient, cubemap: null } };
    }, 'VMSC', 13, 32 + 21_760);
    const bytes = make(0);
    const { lighting } = decodeMapScene(bytes);
    expect(lighting.lightmap?.directional).toBe(4);
    expect(lighting.localIbl?.probes[0]?.rows[1]).toEqual([-1, 0, 0]);
    expect(lighting.localIbl?.mips.map(({ edge }) => edge)).toEqual([64, 32, 16, 8]);
    expect(lighting.localIbl?.mips[0]?.data.buffer).toBe(bytes);
    expect(lighting.fog?.gradient?.height).toEqual([20, 200, 2]);
    expect(() => decodeMapScene(make(1))).toThrow('地图文件无效');
    expect(() => decodeMapScene(make(0, 2))).toThrow('地图文件无效');
    expect(() => decodeMapScene(bytes.slice(0, -4))).toThrow('地图文件无效');
  });

  it('rejects a malformed detail slot or missing BRDF bytes', () => {
    const detail: MapDetail = {
      layer: 0, color: 0, normal: null, mask: 1, mode: 'mod2x',
      uv: [4, 0, 0, 0, 4, 0], uvSet: 1, maskUvSet: 2,
      strength: 1, blendFactor: 0.5, blendToFull: 0, gamma22: false, tint: [1, 1, 1],
    };
    const withDetail = (change: Partial<typeof detail>) => scene((value) => {
      value.materials[0]!['response'] = { ...MATERIAL.response, detail: [{ ...detail, ...change }] };
    });
    expect(decodeMapScene(withDetail({})).materials[0]!.response?.detail).toEqual([detail]);
    expect(() => decodeMapScene(withDetail({ normal: 1 }))).toThrow('地图文件无效');
    expect(() => decodeMapScene(withDetail({ layer: 1 }))).toThrow('地图文件无效');
    expect(() => decodeMapScene(scene((value) => { value.environment_brdf = 88; }))).toThrow('地图文件无效');
  });

  it('reads the irradiance cube faces and sunlight directly from the Rust sidecar', () => {
    const path = new URL('../../../../crates/source-assets/tests/fixtures/map_light_probes.vlpv', import.meta.url);
    const buffer = Uint8Array.from(readFileSync(path)).buffer;
    const [volume] = decodeMapLightProbes(buffer);
    const aliased = buffer.slice(0);
    const jsonSize = new DataView(aliased).getUint32(8, true);
    const manifest = new Uint8Array(aliased, 16, jsonSize);
    const text = new TextDecoder().decode(manifest);
    const changed = text.replace(/"sun":(\d+)/, (_, offset: string) => '"sun":' + '0'.padEnd(offset.length));
    expect(changed).not.toBe(text);
    manifest.set(new TextEncoder().encode(changed));
    expect(() => decodeMapLightProbes(aliased)).toThrow('Invalid asset container');
    const extended = new Uint8Array(buffer.byteLength + 4);
    extended.set(new Uint8Array(buffer));
    expect(() => decodeMapLightProbes(extended.buffer)).toThrow('Invalid asset container');
    expect(volume!.sun.buffer).toBe(buffer);
    expect(volume!.irradiance.buffer).toBe(buffer);
    expect(volume!.irradiance.length).toBe(6 * volume!.dimensions.reduce((a, b) => a * b, 1));
    expect(() => decodeMapLightProbes(buffer.slice(0, buffer.byteLength - 8))).toThrow('Invalid asset container');
  });

  it('keeps the normal and AO coordinates independent and validates their channels', () => {
    const layer = {
      normalRoughness: 0, normalUv: [2, 0, 0, 0, 2, 0], normalUvSet: 1,
      occlusion: 1, occlusionChannel: 'r', occlusionUv: [1, 0, 0.25, 0, 1, 0], occlusionUvSet: 2,
    };
    const withLayers = (layers: unknown[]) => scene((value) => { value.materials[0]!['surfaceLayers'] = layers; });
    expect(decodeMapScene(withLayers([layer])).materials[0]!.surfaceLayers).toEqual([layer]);
    for (const layers of [
      [{ ...layer, occlusionChannel: 'a' }], [{ ...layer, normalRoughness: 1 }], [{ ...layer, normalUvSet: 3 }],
      [{ ...layer, occlusionUv: [1, 1] }], [layer, layer],
    ]) expect(() => decodeMapScene(withLayers(layers))).toThrow('地图文件无效');
  });

  it('requires the five weights and linear RGB tints of authored bloom', () => {
    const params = { addStrength: 0, screenStrength: 0.125, blurStrength: 0,
      threshold: 1, thresholdWidth: 0, weights: [0.1, 0.1, 0.2, 0.2, 0.4], tints: Array.from({ length: 5 }, () => [1, 1, 1]) };
    const read = (bloom: unknown) => decodeMapScene(scene((value) => { value.lighting = { ...LIGHTING, bloom }; })).lighting.bloom;
    expect(read(null)).toBeNull();
    expect(read(params)).toEqual(params);
    for (const change of [{ weights: [1, 1, 1, 1] }, { tints: [[1, 1, 1]] }, { tints: Array.from({ length: 5 }, () => [1, 1]) },
      { threshold: null }]) expect(() => read({ ...params, ...change })).toThrow('地图文件无效');
  });

  it('requires an authored exposure descriptor with ordered positive bounds and valid rates', () => {
    const read = (exposure: unknown) => decodeMapScene(scene((value) => { value.lighting = { ...LIGHTING, exposure }; })).lighting.exposure;
    expect(read(LIGHTING.exposure)).toEqual(LIGHTING.exposure);
    expect(() => read(undefined)).toThrow('地图文件无效');
    for (const change of [{ enabled: 1 }, { min: 0 }, { max: 0.6 }, { speedUp: -1 }, { speedDown: null }, { biasScale: 0 },
      { compensation: 0 }, { compensation: undefined }]) {
      expect(() => read({ ...LIGHTING.exposure, ...change })).toThrow('地图文件无效');
    }
  });

  it('rejects color correction dimensions or offsets outside the binary section', () => {
    const read = (size: number, data: number) => decodeMapScene(scene((value) => {
      value.lighting = { ...LIGHTING, colorCorrection: { size, data } };
    }));
    for (const [size, offset] of [[0, 0], [2.5, 0], [32, 0], [1, 1], [1, 256]] as const)
      expect(() => read(size, offset)).toThrow('地图文件无效');
  });

  it('decodes contiguous opaque sections and rejects gaps, overlays, or invalid bounds', () => {
    const part = { indexCount: 3, min: [1, 2, 3], max: [7, 8, 65_535] };
    const split = (batch: Record<string, unknown>) => Object.assign(batch, {
      overlay: false, indexCount: 6, sections: [part, part],
    });
    expect(decodeMapScene(scene((value) => { split(value.batches[0]!); })).batches[0]!.sections).toEqual([part, part]);
    for (const broken of [
      { sections: [part, { ...part, indexCount: 4 }] },
      { indexCount: 3 },
      { overlay: true },
      { sections: [part, { ...part, max: [0, 0, 0] }] },
    ]) {
      expect(() => decodeMapScene(scene((value) => { Object.assign(split(value.batches[0]!), broken); }))).toThrow('地图文件无效');
    }
  });

  it('builds every array as a view onto the received buffer', () => {
    const buffer = scene();
    const map = decodeMapScene(buffer);
    expect(map.origin).toEqual([-8, -16, 0]);
    expect(map.step).toEqual([0.5, 0.25, 0.125]);
    expect(map.materials).toEqual([MATERIAL]);
    expect([map.sky, map.backdrop]).toEqual([null, null]);
    const batch = map.batches[0]!;
    expect(batch).toMatchObject({ material: 0, overlay: true, order: 3, uvOrigin: [0, -1], uvStep: [0.001, 0.002] });
    expect(Array.from(batch.positions)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 65_535]);
    expect(Array.from(batch.uvs)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(Array.from(batch.tints!.slice(0, 4))).toEqual([255, 128, 0, 64]);
    expect(batch.tints).toHaveLength(12);
    expect(Array.from(batch.indices)).toEqual([0, 1, 2]);
    expect(map.textures.map((texture) => [texture.encoding, texture.mips.map((mip) => mip.data.length)])).toEqual([['bc1', [32, 8]], ['r8', [4]]]);
    for (const view of [batch.positions, batch.uvs, batch.tints!, batch.indices, map.textures[0]!.mips[0]!.data]) expect(view.buffer).toBe(buffer);
  });

  it('accepts an untinted batch of an untextured material', () => {
    const map = decodeMapScene(scene((value) => {
      value.materials[0] = { ...value.materials[0], texture: null, tintMask: null };
      value.batches[0]!['tints'] = null;
    }));
    expect(map.materials[0]).toMatchObject({ texture: null, tintMask: null });
    expect(map.batches[0]!.tints).toBeNull();
  });

  it('accepts a batch lit by vertex, and none on an unlit material', () => {
    const map = decodeMapScene(scene());
    expect(map.lighting).toEqual(LIGHTING);
    expect(Array.from(map.batches[0]!.light!.slice(0, 4))).toEqual([255, 128, 0, 64]);
    expect(decodeMapScene(scene((value) => {
      value.materials[0]!['unlit'] = true;
      value.batches[0]!['light'] = null;
    })).batches[0]!.light).toBeNull();
  });

  it.each<[string, (value: Manifest) => void]>([
    ['a view past the end', (value) => { value.batches[0]!['indices'] = 92; }],
    ['an unaligned view', (value) => { value.batches[0]!['positions'] = 46; }],
    ['a mip past the end', (value) => { value.textures[1]!.mips[0]!.offset = BINARY_BYTES; }],
    ['a short mip', (value) => { value.textures[0]!.mips[1]!.length = 4; }],
    ['a texture without mips', (value) => { value.textures[1]!.mips = []; }],
    ['an unknown encoding', (value) => { value.textures[0]!.encoding = 'astc'; }],
    ['an unknown alpha mode', (value) => { value.materials[0]!['alpha'] = 'screen'; }],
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
    ['lightmap coordinates without a lightmap', (value) => { value.batches[0]!['lightmapUvs'] = 76; }],
    ['lightmap coordinates without probe light', (value) => { value.batches[0]!['light'] = null; value.batches[0]!['lightmapUvs'] = 76; }],
    ['a light view past the end', (value) => { value.batches[0]!['light'] = 88; }],
    ['a second set past the end', (value) => { value.batches[0]!['uvs2'] = { origin: [0, 0], step: [1, 1], offset: 88 }; }],
    ['a paint view past the end', (value) => { value.batches[0]!['paint'] = 88; }],
  ])('rejects %s', (_, change) => {
    expect(() => decodeMapScene(scene(change))).toThrow('地图文件无效');
  });

  it('rejects another magic or version and every truncation', () => {
    expect(() => decodeMapScene(scene(undefined, 'VMAP'))).toThrow('地图文件无效');
    expect(() => decodeMapScene(scene(undefined, 'VMSC', 12))).toThrow('地图文件无效');
    const whole = scene();
    // The last two bytes are alignment padding that no view covers.
    for (let length = 0; length < whole.byteLength - 2; length += 1) expect(() => decodeMapScene(whole.slice(0, length))).toThrow('地图文件无效');
    const oversized = scene();
    new DataView(oversized).setUint32(8, 0xfffffffc, true);
    expect(() => decodeMapScene(oversized)).toThrow('地图文件无效');
  });

  describe('the golden artifact written by the Rust encoder', () => {
    const path = new URL('../../../../crates/source-assets/tests/fixtures/map_scene.vmsc', import.meta.url);
    const golden = () => Uint8Array.from(readFileSync(path)).buffer;

    // oxlint-disable-next-line typescript/no-explicit-any -- each case rewrites a deep member of the parsed golden manifest JSON in place; the decoder under test is what validates it
    type GoldenEdit = (value: any) => void;

    /** The golden artifact with its manifest edited; the binary section is untouched. */
    function edited(change: GoldenEdit): ArrayBuffer {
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

    it('decodes the geometry and materials', () => {
      const map = decodeMapScene(golden());
      const [cutout, untextured] = map.materials;
      expect(cutout).toMatchObject({ alpha: 'cutout', alphaCutoff: 0.5, twoSided: true, uvScale: [2, 1], uvOffset: [0.25, 0], unlit: false });
      expect(map.textures[cutout!.texture!]).toMatchObject({ encoding: 'rgba8', mips: [{ width: 4, height: 4 }, { width: 2, height: 2 }] });
      expect(map.textures[cutout!.tintMask!]!.encoding).toBe('r8');
      expect(untextured).toMatchObject({ texture: null, tintMask: null, alpha: 'opaque', blend: null, water: null, animation: null });
      expect(map.batches.map((batch) => [batch.material, batch.overlay, batch.order, batch.tints !== null])).toEqual([
        [0, false, 0, true], [1, false, 0, false], [1, true, 2, true], [2, false, 0, true],
        [3, false, 0, false], [4, false, 0, false], [5, false, 0, false], [6, false, 0, false],
      ]);
      for (const batch of [...map.batches, ...map.sky!.batches]) {
        expect(batch.indices.every((index) => index < batch.positions.length / 3)).toBe(true);
      }
    });

    it('decodes a separate prop-local grid and keeps the spawn lighting', () => {
      const map = decodeMapScene(golden());
      expect(map.dynamicProps).toHaveLength(1);
      const prop = map.dynamicProps[0]!;
      expect(prop).toMatchObject({
        entityIndex: 11, hammerUniqueId: 'scene:11', kind: 'rotatingDoor',
        classname: 'prop_door_rotating', name: 'test_door', model: 'fixture/door.vmdl',
        pivotOrigin: [1024, -128, 32], initialAngles: [0, 90, 0], initiallyVisible: true,
        health: 50, spawnflags: 8192, distance: 89,
      });
      const batch = prop.batches[0]!;
      expect(prop.batches).toHaveLength(1);
      expect(batch.material).toBe(map.batches[1]!.material);
      expect(map.batches).not.toContain(batch);
      const local = prop.origin.map((origin, axis) => origin + prop.step[axis]! * batch.positions[axis]!);
      expect(local).toEqual([-8, 16, 0]);
      expect(batch.light).toEqual(map.sky!.batches[0]!.light);
      expect(batch.positions.buffer).toBe(map.batches[0]!.positions.buffer);
    });

    it('rejects invalid prop identity, transforms and batch views', () => {
      const changes: GoldenEdit[] = [
        (value) => { delete value.dynamic_props; },
        (value) => { value.dynamic_props.push(value.dynamic_props[0]); },
        (value) => { value.dynamic_props[0].kind = 'door'; },
        (value) => { value.dynamic_props[0].initialAngles = [0, 0]; },
        (value) => { value.dynamic_props[0].geometry.position.step[0] = 0; },
        (value) => { value.dynamic_props[0].geometry.batches[0].material = 99; },
        (value) => { value.dynamic_props[0].geometry.batches[0].uvs = 0xffff_fffc; },
      ];
      for (const change of changes) {
        expect(() => decodeMapScene(edited(change))).toThrow('地图文件无效');
      }
    });

    it('decodes the blends, water and animation', () => {
      const map = decodeMapScene(golden());
      const [, , height, mask, decal, water, flame] = map.materials;
      expect(height!.blend).toMatchObject({ kind: 'height', newBlending: true, colorTint: [1, 0.5, 0.25], modelTintAmount: 0.75 });
      const blend = height!.blend as Extract<MapBlend, { kind: 'height' }>;
      expect(blend.layers.map((layer) => [layer.uvSet, layer.vertexColorMode, layer.correct !== null, layer.facing !== null]))
        .toEqual([[1, 0, false, false], [2, 1, true, false], [0, 2, false, true]]);
      expect(blend.layers[0]!.texture).toBe(height!.texture);
      expect(blend.overlay).toMatchObject({ uvSet: 2, layerStrength: [1, 0.5, 0], maskStrength: [0, 1, -1], darkness: 0.5 });
      expect(mask!.blend).toMatchObject({ kind: 'mask', layer2Uv: [0, -1, 0.5, 1, 0, 0],
        mask: { channel: 'r', softness: { source: 'paintAlpha' }, border: { offset: 0.125, tint: [0.25, 0.5, 0.25] } } });
      const maskTexture = (mask!.blend as { mask: { texture: number } }).mask.texture;
      expect(map.textures[maskTexture]!.encoding).toBe('r8');
      expect(decal!.blend).toMatchObject({ kind: 'decal', multiply: true });
      const [surface] = decal!.surfaceLayers;
      expect(map.textures[surface!.normalRoughness!]!.encoding).toBe('rgba8');
      expect(map.textures[surface!.occlusion!]!.encoding).toBe('r8');
      expect(surface!.occlusionChannel).toBe('r');
      expect(water).toMatchObject({ texture: null, alpha: 'blend', water: { iterations: 3, depth: 24, planeOffset: 0,
        glossiness: 0.75, debrisScale: 256, specularPower: 300 } });
      expect(flame).toMatchObject({ unlit: true, alpha: 'additive', scroll: [0.5, 0], animation: { grid: [2, 2], frames: 3, offsetSeconds: 0 } });

      const blended = map.batches[3]!;
      expect(Array.from(blended.uvs2!.data)).toHaveLength(8);
      expect(blended.uvs2).toMatchObject({ origin: [0, 0] });
      expect(Array.from(blended.paint!.slice(8, 12))).toEqual([255, 255, 0, 64]);
      expect(Array.from(blended.colors!.slice(8, 12))).toEqual([200, 120, 80, 255]);
    });

    it('decodes the lighting, the 3D skybox and the sky cube', () => {
      const buffer = golden();
      const map = decodeMapScene(buffer);
      const lighting = map.lighting;
      expect(map.hasLightProbes).toBe(true);
      expect(map.actorLighting).toEqual({
        origin: [0, 0, 0], step: 96, dimensions: [2, 1, 1],
        data: new Uint8Array([128, 128, 128, 64, 255, 192, 64, 255]),
      });
      expect(lighting.sunColor).toEqual([3, 2.25, 1.375]);
      expect(lighting.tonemap.scale).toBe(2.25);
      expect(lighting.colorCorrection?.size).toBe(2);
      expect(lighting.colorCorrection?.data).toEqual(Uint8Array.from({ length: 32 }, (_, i) => i));
      expect(lighting.colorCorrection?.data.buffer).toBe(buffer);
      expect(lighting.exposure).toEqual({ enabled: true, min: 0.5, max: 1.8, speedUp: 1.25, speedDown: 2, biasScale: 2, compensation: 0.5, metering: null });
      expect(lighting.bloom).toEqual({ addStrength: 0.25, screenStrength: 0.5, blurStrength: 0.125,
        threshold: 1, thresholdWidth: 1.5, weights: [0.1, 0.2, 0.3, 0.15, 0.25],
        tints: [[1, 0.75, 0.5], [0.5, 0.75, 1], [1, 1, 1], [1, 1, 1], [1, 1, 1]] });
      expect(lighting.lightmap).toMatchObject({ shadowMask: [1, 0, 0, 0], uvScale: [1.25, 1.25] });
      expect([lighting.lightmap!.irradiance, lighting.lightmap!.shadow].map((index) => [map.textures[index]!.encoding, map.textures[index]!.mips[0]!.data.length]))
        .toEqual([['bc6h', 64], ['bc4', 32]]);
      expect(Array.from(map.batches[1]!.lightmapUvs!)).toEqual([0, 0, 52_428, 0, 52_428, 52_428, 0, 52_428]);
      expect(map.batches.map((batch) => [batch.lightmapUvs !== null, batch.light !== null])).toEqual([
        [false, true], [true, true], [false, true], [true, true], [false, true], [false, true], [false, true], [false, false],
      ]);
      const sky = map.sky!;
      expect(sky).toMatchObject({ reference: [0, 0, 4], camera: { origin: [8, -8, 2], scale: 16 }, origin: [-512, 512, 0] });
      expect(sky.batches.map((batch) => [batch.material, batch.light !== null, batch.lightmapUvs])).toEqual([[1, true, null]]);
      expect(map.backdrop).toMatchObject({ size: 8, intensity: [1, 0.875, 0.75], yaw: 146.25 });
      expect(map.backdrop!.mips.map((mip) => mip.length)).toEqual([384, 96]);
      for (const view of [sky.batches[0]!.light!, map.batches[1]!.lightmapUvs!, map.batches[3]!.uvs2!.data, map.backdrop!.mips[0]!]) {
        expect(view.buffer).toBe(buffer);
      }
    });

    it.each<[string, GoldenEdit]>([
      ['a lightmap of the wrong encoding', (value) => { value.lighting.lightmap.irradiance = 0; }],
      ['a shadow that is not BC4 or BC7', (value) => { value.lighting.lightmap.shadow = value.lighting.lightmap.irradiance; }],
      ['a lightmap with two levels', (value) => {
        const mips = value.textures[value.lighting.lightmap.irradiance].mips;
        mips.push(mips[0]);
      }],
      ['a lightmap used as a colour', (value) => {
        const index = value.lighting.lightmap.shadow;
        value.textures[index] = { encoding: 'bc7', mips: [{ width: 8, height: 8, offset: 0, length: 64 }] };
        value.materials[0].texture = index;
      }],
      ['lightmap coordinates in the sky', (value) => { value.sky.batches[0].lightmapUvs = 0; }],
      ['a lightmapped batch without probe light', (value) => { value.batches[1].light = null; }],
      ['a layer texture out of range', (value) => { value.materials[2].blend.layers[1].texture = 99; }],
      ['a mask as a height', (value) => { value.materials[2].blend.layers[0].height = 1; }],
      ['an empty layer list', (value) => { value.materials[2].blend.layers.length = 0; }],
      ['an unknown coordinate set', (value) => { value.materials[2].blend.layers[0].uvSet = 3; }],
      ['an unknown vertex colour mode', (value) => { value.materials[2].blend.layers[0].vertexColorMode = 3; }],
      ['a short colour matrix', (value) => { value.materials[2].blend.layers[0].tinted.length = 9; }],
      ['another colour than layer 1', (value) => { value.materials[2].texture = 4; }],
      ['a tint mask on a height blend', (value) => { value.materials[2].tintMask = 1; }],
      ['an unknown blend kind', (value) => { value.materials[3].blend.kind = 'screen'; }],
      ['an unknown softness source', (value) => { value.materials[3].blend.mask.softness = { source: 'noise' }; }],
      ['a decal texture out of range', (value) => { value.materials[4].blend.texture = 99; }],
      ['water without waves', (value) => { value.materials[5].water.waves = null; }],
      ['five wave octaves', (value) => { value.materials[5].water.iterations = 5; }],
      ['a missing water number', (value) => { delete value.materials[5].water.reflectance; }],
      ['water that also blends layers', (value) => { value.materials[5].blend = value.materials[4].blend; }],
      ['more frames than cells', (value) => { value.materials[6].animation.frames = 5; }],
      ['a fractional grid', (value) => { value.materials[6].animation.grid = [1.5, 2]; }],
      ['a still frame time', (value) => { value.materials[6].animation.frameSeconds = 0; }],
      ['a flat sky camera', (value) => { value.sky.camera.scale = 0; }],
      ['a flat sky grid', (value) => { value.sky.position.step = [1, 0, 1]; }],
      ['a large sky cube', (value) => { value.backdrop.size = 1024; }],
      ['a short sky level', (value) => { value.backdrop.mips[0].length = 368; }],
      ['a sky cube without levels', (value) => { value.backdrop.mips = []; }],
      ['a level smaller than a texel', (value) => { value.backdrop.size = 1; value.backdrop.mips[0].length = 96; }],
      ['a left out sky', (value) => { delete value.sky; }],
    ])('is rejected with %s', (_, change) => {
      expect(() => decodeMapScene(edited(() => undefined))).not.toThrow();
      expect(() => decodeMapScene(edited(change))).toThrow('地图文件无效');
    });
  });
});
