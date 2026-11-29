import { readFileSync } from 'node:fs';

import { describe, expect, it } from 'vitest';

import { decodeMapScene } from './mapSceneBinary';

interface Manifest {
  position: { origin: unknown; step: unknown };
  textures: { encoding: string; mips: { width: number; height: number; offset: number; length: number }[] }[];
  materials: Record<string, unknown>[];
  batches: Record<string, unknown>[];
}

/** One textured triangle; the binary section is laid out by hand. */
function manifest(): Manifest {
  return {
    position: { origin: [-8, -16, 0], step: [0.5, 0.25, 0.125] },
    textures: [
      { encoding: 'bc1', mips: [{ width: 8, height: 8, offset: 0, length: 32 }, { width: 4, height: 4, offset: 32, length: 8 }] },
      { encoding: 'r8', mips: [{ width: 2, height: 2, offset: 40, length: 4 }] },
    ],
    materials: [{ texture: 0, tintMask: 1, alpha: 'cutout', alphaCutoff: 0.5, opacity: 1, twoSided: true, uvScale: [2, 1], uvOffset: [0.25, 0] }],
    batches: [{ material: 0, overlay: true, order: 3, vertexCount: 3, indexCount: 3, uvOrigin: [0, -1], uvStep: [0.001, 0.002],
      positions: 44, uvs: 64, tints: 76, indices: 88 }],
  };
}

const BINARY_BYTES = 96;

function scene(change: (value: Manifest) => void = () => undefined, magic = 'VMSC', version = 1): ArrayBuffer {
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
  [1, 2, 3, 4, 5, 6, 7, 8, 65_535].forEach((q, index) => binary.setUint16(44 + index * 2, q, true));
  [0, 1, 2, 3, 4, 5].forEach((q, index) => binary.setUint16(64 + index * 2, q, true));
  [255, 128, 0, 64].forEach((byte, index) => binary.setUint8(76 + index, byte));
  [0, 1, 2].forEach((vertex, index) => binary.setUint16(88 + index * 2, vertex, true));
  return output.buffer;
}

describe('VMSC map scene', () => {
  it('builds every array as a view onto the received buffer', () => {
    const buffer = scene();
    const map = decodeMapScene(buffer);
    expect(map.origin).toEqual([-8, -16, 0]);
    expect(map.step).toEqual([0.5, 0.25, 0.125]);
    expect(map.materials).toEqual([{ texture: 0, tintMask: 1, alpha: 'cutout', alphaCutoff: 0.5, opacity: 1, twoSided: true, uvScale: [2, 1], uvOffset: [0.25, 0] }]);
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
    ['a flat position grid', (value) => { value.position.step = [0.5, 0, 0.125]; }],
    ['a non-numeric origin', (value) => { value.position.origin = [0, null, 0]; }],
  ])('rejects %s', (_, change) => {
    expect(() => decodeMapScene(scene(change))).toThrow('地图文件无效');
  });

  it('rejects another magic or version and every truncation', () => {
    expect(() => decodeMapScene(scene(undefined, 'VMAP'))).toThrow('地图文件无效');
    expect(() => decodeMapScene(scene(undefined, 'VMSC', 2))).toThrow('地图文件无效');
    const whole = scene();
    // The last two bytes are alignment padding that no view covers.
    for (let length = 0; length < whole.byteLength - 2; length += 1) expect(() => decodeMapScene(whole.slice(0, length))).toThrow();
    const oversized = scene();
    new DataView(oversized).setUint32(8, 0xfffffffc, true);
    expect(() => decodeMapScene(oversized)).toThrow('地图文件无效');
  });

  it('decodes the golden artifact written by the Rust encoder', () => {
    const path = new URL('../../../../crates/source-assets/tests/fixtures/map_scene.vmsc', import.meta.url);
    const map = decodeMapScene(Uint8Array.from(readFileSync(path)).buffer);
    const [cutout, untextured] = map.materials;
    expect(cutout).toMatchObject({ alpha: 'cutout', alphaCutoff: 0.5, twoSided: true, uvScale: [2, 1], uvOffset: [0.25, 0] });
    expect(map.textures[cutout!.texture!]).toMatchObject({ encoding: 'rgba8', mips: [{ width: 4, height: 4 }, { width: 2, height: 2 }] });
    expect(map.textures[cutout!.tintMask!]!.encoding).toBe('r8');
    expect(untextured).toMatchObject({ texture: null, tintMask: null, alpha: 'opaque' });
    expect(map.batches.map((batch) => [batch.material, batch.overlay, batch.order, batch.tints !== null])).toEqual([
      [0, false, 0, true], [1, false, 0, false], [1, true, 2, true],
    ]);
    for (const batch of map.batches) {
      expect(batch.indices.every((index) => index < batch.positions.length / 3)).toBe(true);
    }
  });
});
