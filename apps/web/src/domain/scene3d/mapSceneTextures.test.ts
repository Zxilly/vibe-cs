import {
  ClampToEdgeWrapping, LinearMipmapLinearFilter, NoColorSpace, RED_GREEN_RGTC2_Format, RGBFormat,
  RGFormat, UnsignedInt5999Type,
} from 'three';
import { expect, it } from 'vitest';

import {
  CUBE_EXTENSION, CUBE_FEATURE, createBc5Fallback, createReflectionTexture, createTexture,
  hasBptcSupport, hasTextureSupport, textureAnisotropy, textureExtension, textureFeature,
} from './mapSceneTextures';

it('uploads the prefiltered reflection levels as a linear HDR atlas', () => {
  const mips = [64, 32, 16, 8].map((edge) => ({ edge, data: new Uint32Array(edge ** 2) }));
  const texture = createReflectionTexture({ slices: 1, columns: 1, probes: [], mips });
  expect([texture.format, texture.type, texture.colorSpace, texture.wrapS, texture.minFilter]).toEqual(
    [RGBFormat, UnsignedInt5999Type, NoColorSpace, ClampToEdgeWrapping, LinearMipmapLinearFilter]);
  expect(texture.generateMipmaps).toBe(false);
  expect(texture.mipmaps?.map(({ width }) => width)).toEqual([64, 32, 16, 8]);
  expect(texture.mipmaps?.[2]).toMatchObject({ data: mips[2]!.data });
  texture.dispose();
});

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
  expect(textureFeature('bc5')).toBe(CUBE_FEATURE);
  expect(textureFeature('rgba8')).toBeNull();
  expect(native.format).toBe(RED_GREEN_RGTC2_Format);
  expect(native.mipmaps[0]).toBe(source.mips[0]);
  const fallback = createBc5Fallback(source);
  expect([fallback.format, fallback.colorSpace, fallback.minFilter]).toEqual([RGFormat, NoColorSpace, LinearMipmapLinearFilter]);
  expect(fallback.image.data).toEqual(Uint8Array.from([
    210, 10, 0, 110, 180, 30, 150, 50, 255, 127,
    120, 70, 90, 90, 60, 0, 30, 255, 146, 127,
    210, 10, 0, 110, 180, 30, 150, 50, 255, 127,
  ]));
  expect(fallback.mipmaps[1]).toMatchObject({ data: Uint8Array.from([255, 127, 0, 127]) });
  native.dispose();
  fallback.dispose();
});

it('requests sixteen-fold anisotropy for repeating maps and clamps via WebGPURenderer capabilities', () => {
  const data = { encoding: 'rgba8' as const, mips: [{ width: 1, height: 1, data: new Uint8Array(4) }] };
  const repeated = createTexture(data, false);
  const atlas = createTexture(data, false, 'clamp');
  expect([repeated.anisotropy, atlas.anisotropy]).toEqual([16, 1]);
  expect(textureAnisotropy(repeated, { getMaxAnisotropy: () => 8 })).toBe(8);
  expect(textureAnisotropy(atlas, { getMaxAnisotropy: () => 8 })).toBe(1);
  expect(hasBptcSupport({ hasFeature: (name) => name === CUBE_FEATURE })).toBe(true);
  expect(hasBptcSupport({ hasFeature: (name) => name === CUBE_EXTENSION })).toBe(true);
  expect(hasBptcSupport({ hasFeature: () => false })).toBe(false);
  expect(hasTextureSupport({ hasFeature: (name) => name === CUBE_FEATURE }, 'bc7', true)).toBe(true);
  expect(hasTextureSupport({ hasFeature: () => false }, 'rgba8', true)).toBe(true);
  expect(hasTextureSupport({ hasFeature: () => false }, 'bc6h', false)).toBe(false);
  repeated.dispose();
  atlas.dispose();
});
