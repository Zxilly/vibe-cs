import { LinearMipmapLinearFilter, NoColorSpace, RED_GREEN_RGTC2_Format, RGFormat } from 'three';
import { expect, it } from 'vitest';

import { createBc5Fallback, createTexture, textureExtension } from './mapSceneTextures';

it('uploads native BC5 or decodes its two palettes, cropped blocks and each stored mip to linear RG8', () => {
  // Selectors 0 through 7 repeated twice, little-endian in six bytes.
  const indices = [0x88, 0xc6, 0xfa, 0x88, 0xc6, 0xfa];
  const block = [210, 0, ...indices, 10, 110, ...indices];
  const other = [255, 0, ...indices, 127, 127, ...indices];
  const source = { encoding: 'bc5' as const, mips: [
    { width: 5, height: 3, data: Uint8Array.from([...block, ...other]) },
    { width: 2, height: 1, data: Uint8Array.from(other) },
  ] };
  const native = createTexture(source, false);
  expect(textureExtension('bc5', false)).toBe('EXT_texture_compression_rgtc');
  expect(native.format).toBe(RED_GREEN_RGTC2_Format);
  expect(native.mipmaps![0]).toBe(source.mips[0]);
  const fallback = createBc5Fallback(source);
  expect([fallback.format, fallback.colorSpace, fallback.minFilter]).toEqual([RGFormat, NoColorSpace, LinearMipmapLinearFilter]);
  expect(fallback.image.data).toEqual(Uint8Array.from([
    210, 10, 0, 110, 180, 30, 150, 50, 255, 127,
    120, 70, 90, 90, 60, 0, 30, 255, 146, 127,
    210, 10, 0, 110, 180, 30, 150, 50, 255, 127,
  ]));
  expect(fallback.mipmaps![1]).toMatchObject({ data: Uint8Array.from([255, 127, 0, 127]) });
});
