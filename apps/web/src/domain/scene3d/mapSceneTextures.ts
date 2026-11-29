/** Uploads of a map scene's blocks and texels, exactly as listed: one set per renderer. */
import {
  ClampToEdgeWrapping, CompressedCubeTexture, CompressedTexture, DataTexture, LinearFilter, LinearMipmapLinearFilter,
  NoColorSpace, RED_RGTC1_Format, RedFormat, RepeatWrapping, RGB_BPTC_UNSIGNED_Format, RGB_S3TC_DXT1_Format,
  RGBA_BPTC_Format, RGBA_S3TC_DXT5_Format, RGBAFormat, SRGBColorSpace, type Texture,
} from 'three';

import type { MapBackdrop, MapTexture, MapTextureEncoding } from '../../data/mapSceneBinary';

const ANISOTROPY = 4;
// BC1 is opaque colour here; its alpha variant would punch holes into walls.
const COMPRESSED_FORMATS = {
  bc1: RGB_S3TC_DXT1_Format, bc3: RGBA_S3TC_DXT5_Format, bc4: RED_RGTC1_Format, bc6h: RGB_BPTC_UNSIGNED_Format, bc7: RGBA_BPTC_Format,
} as const;

/** The sky cube's blocks are BC6H. */
export const CUBE_EXTENSION = 'EXT_texture_compression_bptc';

/**
 * The WebGL extension a texture needs, null where none is. Without it Three
 * skips the upload and still draws: black surfaces, or every baked shadow gone.
 */
export function textureExtension(encoding: MapTextureEncoding, srgb: boolean): string | null {
  if (encoding === 'bc1' || encoding === 'bc3') return srgb ? 'WEBGL_compressed_texture_s3tc_srgb' : 'WEBGL_compressed_texture_s3tc';
  if (encoding === 'bc4') return 'EXT_texture_compression_rgtc';
  if (encoding === 'bc6h' || encoding === 'bc7') return 'EXT_texture_compression_bptc';
  return null;
}

/**
 * `repeat` is a material texture. `clamp` is a lightmap atlas: one level, no
 * neighbouring charts pulled in by repeating or by anisotropic samples.
 */
export function createTexture({ encoding, mips }: MapTexture, srgb: boolean, wrap: 'repeat' | 'clamp' = 'repeat'): Texture {
  const { width, height, data } = mips[0]!;
  let texture: Texture;
  if (encoding === 'rgba8' || encoding === 'r8') {
    const raw = new DataTexture(data as Uint8Array<ArrayBuffer>, width, height, encoding === 'r8' ? RedFormat : RGBAFormat);
    // Includes the base level, and is exactly the storage Three allocates.
    raw.mipmaps = [...mips] as unknown as DataTexture['mipmaps'];
    texture = raw;
  } else {
    texture = new CompressedTexture([...mips] as unknown as ImageData[], width, height, COMPRESSED_FORMATS[encoding]);
  }
  texture.colorSpace = srgb ? SRGBColorSpace : NoColorSpace;
  texture.wrapS = texture.wrapT = wrap === 'repeat' ? RepeatWrapping : ClampToEdgeWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = mips.length > 1 ? LinearMipmapLinearFilter : LinearFilter;
  texture.anisotropy = wrap === 'repeat' ? ANISOTROPY : 1;
  texture.flipY = false;
  texture.generateMipmaps = false;
  texture.needsUpdate = true;
  return texture;
}

/** Linear HDR faces, listed +X -X +Y -Y +Z -Z within each level, in GL's order and orientation. */
export function createCubeTexture({ size, mips }: MapBackdrop): Texture {
  const faces = Array.from({ length: 6 }, (_, face) => ({
    width: size,
    height: size,
    mipmaps: mips.map((level, index) => {
      const edge = size >> index;
      const bytes = level.length / 6;
      return { width: edge, height: edge, data: level.subarray(face * bytes, (face + 1) * bytes) };
    }),
  }));
  const texture = new CompressedCubeTexture(faces as unknown as CompressedTexture[], RGB_BPTC_UNSIGNED_Format);
  texture.colorSpace = NoColorSpace;
  texture.magFilter = LinearFilter;
  texture.minFilter = mips.length > 1 ? LinearMipmapLinearFilter : LinearFilter;
  texture.generateMipmaps = false;
  texture.needsUpdate = true;
  return texture;
}
