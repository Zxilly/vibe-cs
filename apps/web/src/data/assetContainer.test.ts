import { describe, expect, it } from 'vitest';

import { levelBytes, openAssetContainer } from './assetContainer';

const INVALID = 'Invalid asset container';

/** A container as source-assets frames one; the checksum is not read here. */
function container(manifest: unknown, binary: Uint8Array, magic = 'TEST', version = 1): ArrayBuffer {
  let json = new TextEncoder().encode(JSON.stringify(manifest));
  const padded = new Uint8Array(Math.ceil(json.length / 4) * 4).fill(0x20);
  padded.set(json);
  json = padded;
  const output = new Uint8Array(16 + json.length + binary.length);
  for (let index = 0; index < 4; index += 1) output[index] = magic.charCodeAt(index);
  const header = new DataView(output.buffer);
  header.setUint32(4, version, true);
  header.setUint32(8, json.length, true);
  output.set(json, 16);
  output.set(binary, 16 + json.length);
  return output.buffer;
}

describe('openAssetContainer', () => {
  const binary = new Uint8Array(new Float32Array([1.5, -2, 0, 0]).buffer);

  it('reads the manifest and views onto the binary section', () => {
    const opened = openAssetContainer(container({ a: null }, binary), 'TEST', 1);
    expect(opened.manifest).toEqual({ a: null });
    expect([...opened.float32s(0, 2)]).toEqual([1.5, -2]);
    expect(opened.bytes(4, 4).byteOffset).toBe(opened.at(4, 4));
    const texture = opened.texture({ encoding: 'rgba8', mips: [{ width: 1, height: 1, offset: 0, length: 4 }] }, ['rgba8'] as const);
    expect(texture.mips[0]!.data).toHaveLength(4);
  });

  it('refuses another kind, another version, and views outside or unaligned', () => {
    expect(() => openAssetContainer(container({}, binary, 'OTHR'), 'TEST', 1)).toThrow(INVALID);
    expect(() => openAssetContainer(container({}, binary, 'TEST', 2), 'TEST', 1)).toThrow(INVALID);
    expect(() => openAssetContainer(container([], binary), 'TEST', 1)).toThrow(INVALID);
    const opened = openAssetContainer(container({}, binary), 'TEST', 1);
    expect(() => opened.float32s(2, 1)).toThrow(INVALID);
    expect(() => opened.float32s(12, 2)).toThrow(INVALID);
    expect(() => opened.texture({ encoding: 'rgba8', mips: [{ width: 2, height: 1, offset: 0, length: 4 }] }, ['rgba8'] as const)).toThrow(INVALID);
    expect(() => opened.texture({ encoding: 'bc1', mips: [{ width: 4, height: 4, offset: 0, length: 8 }] }, ['rgba8'] as const)).toThrow(INVALID);
    const whole = container({}, binary);
    for (let length = 0; length < 16; length += 1) expect(() => openAssetContainer(whole.slice(0, length), 'TEST', 1)).toThrow(INVALID);
  });

  it('sizes texture levels', () => {
    expect(levelBytes('bc1', 2, 2)).toBe(8);
    expect(levelBytes('bc7', 8, 4)).toBe(32);
    expect(levelBytes('rgba8', 3, 1)).toBe(12);
    expect(levelBytes('r8', 3, 3)).toBe(9);
  });
});
