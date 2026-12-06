/** Uploads of a map scene's blocks and texels, exactly as listed: one set per renderer. */
import {
  ClampToEdgeWrapping, CompressedArrayTexture, CompressedCubeTexture, CompressedTexture, DataTexture, LinearFilter, LinearMipmapLinearFilter,
  NoColorSpace, RED_GREEN_RGTC2_Format, RED_RGTC1_Format, RedFormat, RepeatWrapping, RGB_BPTC_UNSIGNED_Format, RGB_S3TC_DXT1_Format,
  RGBFormat, RGBA_BPTC_Format, RGBA_S3TC_DXT5_Format, RGBAFormat, RGFormat, SRGBColorSpace, UnsignedInt5999Type, type Texture,
} from 'three';
import type { WebGPURenderer } from 'three/webgpu';

import type { AssetTexture, TextureEncoding } from '../../data/assetContainer';
import type { MapBackdrop, MapLocalIbl } from '../../data/mapSceneBinary';
import { GPU_CAPABILITY, type GpuCapability } from './scene3dConstants';

export const TEXTURE_WRAP_MODE = {
  repeat: 'repeat',
  clamp: 'clamp',
} as const;
export type TextureWrapMode = (typeof TEXTURE_WRAP_MODE)[keyof typeof TEXTURE_WRAP_MODE];

const TEXTURE_CONFIG = {
  // Three clamps this request to renderer.getMaxAnisotropy() at upload.
  repeatAnisotropy: 16,
  clampedAnisotropy: 1,
  cubeFaceCount: 6,
  bcBlockEdge: 4,
  bc4PaletteSize: 8,
  bc4HighSteps: 7,
  bc4LowSteps: 5,
  bc4SelectorMask: 7,
  bc4SelectorBits: 3,
  bc4EndpointBytes: 2,
  bc5BlockBytes: 16,
  bc5ChannelBytes: 8,
  bc5ChannelCount: 2,
  maxByteValue: 255,
} as const;

export type AnisotropyRenderer = Pick<WebGPURenderer, 'getMaxAnisotropy'>;
export type FeatureRenderer = Pick<WebGPURenderer, 'hasFeature'>;

export function textureAnisotropy(texture: Texture, renderer: AnisotropyRenderer): number {
  return Math.max(TEXTURE_CONFIG.clampedAnisotropy, Math.min(texture.anisotropy, renderer.getMaxAnisotropy()));
}

type CompressedEncoding = Exclude<TextureEncoding, 'rgba8' | 'r8'>;

// BC1 is opaque colour here; its alpha variant would punch holes into walls.
const COMPRESSED_FORMATS = {
  bc1: RGB_S3TC_DXT1_Format,
  bc3: RGBA_S3TC_DXT5_Format,
  bc4: RED_RGTC1_Format,
  bc5: RED_GREEN_RGTC2_Format,
  bc6h: RGB_BPTC_UNSIGNED_Format,
  bc7: RGBA_BPTC_Format,
} as const satisfies Record<CompressedEncoding, number>;

/** WebGPU feature covering all BC1–BC7 block-compressed formats (including BC6H/BC7 BPTC). */
export const CUBE_FEATURE = GPU_CAPABILITY.textureCompressionBc;

/** The sky cube's blocks are BC6H (BPTC). */
export const CUBE_EXTENSION = GPU_CAPABILITY.bptc;

/**
 * The WebGPU feature a texture encoding needs, or null for uncompressed textures.
 * Under Three's WebGPURenderer, `hasFeature('texture-compression-bc')` covers
 * BC1/BC3/BC4/BC5/BC6H/BC7 on WebGPU and maps cleanly onto WebGL fallback extensions.
 */
export function textureFeature(encoding: TextureEncoding): GpuCapability | null {
  if (encoding === 'rgba8' || encoding === 'r8') return null;
  return CUBE_FEATURE;
}

/**
 * The compression capability key a texture needs, null where none is.
 * Kept alongside `textureFeature` so callers can inspect fine-grained BC family requirements.
 */
export function textureExtension(encoding: TextureEncoding, srgb: boolean): GpuCapability | null {
  if (encoding === 'bc1' || encoding === 'bc3') return srgb ? GPU_CAPABILITY.s3tcSrgb : GPU_CAPABILITY.s3tc;
  if (encoding === 'bc4' || encoding === 'bc5') return GPU_CAPABILITY.rgtc;
  if (encoding === 'bc6h' || encoding === 'bc7') return CUBE_EXTENSION;
  return null;
}

/** Returns true when the renderer supports BC6H/BC7 (BPTC) block compression. */
export function hasBptcSupport(renderer: FeatureRenderer): boolean {
  return renderer.hasFeature(CUBE_FEATURE) || renderer.hasFeature(CUBE_EXTENSION);
}

/** Returns true when the renderer can upload textures with the given encoding. */
export function hasTextureSupport(renderer: FeatureRenderer, encoding: TextureEncoding, srgb = false): boolean {
  const feature = textureFeature(encoding);
  if (feature === null) return true;
  if (renderer.hasFeature(feature)) return true;
  const legacy = textureExtension(encoding, srgb);
  return legacy !== null && renderer.hasFeature(legacy);
}

/** Layers with identical storage layout keep their encoded mip chains and sampling. */
export function createBc7TextureArray(layers: readonly AssetTexture<'bc7'>[]): Texture {
  const first = layers[0]!.mips;
  const { width, height } = first[0]!;
  const mips = first.map((mip, level) => {
    const data = new Uint8Array(mip.data.length * layers.length);
    layers.forEach((layer, index) => data.set(layer.mips[level]!.data, index * mip.data.length));
    return { width: mip.width, height: mip.height, data };
  });
  const array = new CompressedArrayTexture(mips, width, height, layers.length, COMPRESSED_FORMATS.bc7);
  return configureTexture(array, mips.length, false, TEXTURE_WRAP_MODE.repeat);
}

/**
 * `repeat` is a material texture. `clamp` is a lightmap atlas: one level, no
 * neighbouring charts pulled in by repeating or by anisotropic samples.
 */
export function createTexture(
  { encoding, mips }: AssetTexture,
  srgb: boolean,
  wrap: TextureWrapMode = TEXTURE_WRAP_MODE.repeat,
): Texture {
  const { width, height, data } = mips[0]!;
  let texture: Texture;
  if (encoding === 'rgba8' || encoding === 'r8') {
    const raw = new DataTexture(data, width, height, encoding === 'r8' ? RedFormat : RGBAFormat);
    // Includes the base level, and is exactly the storage Three allocates.
    raw.mipmaps = [...mips];
    texture = raw;
  } else {
    texture = new CompressedTexture([...mips], width, height, COMPRESSED_FORMATS[encoding]);
  }
  return configureTexture(texture, mips.length, srgb, wrap);
}

function configureTexture(texture: Texture, levels: number, srgb: boolean, wrap: TextureWrapMode): Texture {
  const isRepeat = wrap === TEXTURE_WRAP_MODE.repeat;
  texture.colorSpace = srgb ? SRGBColorSpace : NoColorSpace;
  texture.wrapS = texture.wrapT = isRepeat ? RepeatWrapping : ClampToEdgeWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = levels > 1 ? LinearMipmapLinearFilter : LinearFilter;
  texture.anisotropy = isRepeat ? TEXTURE_CONFIG.repeatAnisotropy : TEXTURE_CONFIG.clampedAnisotropy;
  texture.flipY = false;
  texture.generateMipmaps = false;
  texture.needsUpdate = true;
  return texture;
}

/** Packed, filterable RGB9_E5. Every tile keeps the same UVs through the mip chain. */
export function createReflectionTexture({ mips }: MapLocalIbl): Texture {
  const { edge, data } = mips[0]!;
  const atlas = new DataTexture(data, edge, edge, RGBFormat, UnsignedInt5999Type);
  atlas.mipmaps = mips.map((mip) => ({ width: mip.edge, height: mip.edge, data: mip.data }));
  return configureTexture(atlas, mips.length, false, TEXTURE_WRAP_MODE.clamp);
}

// BC5 consists of two unsigned BC4 blocks, each with two endpoints and 16 packed 3-bit selectors.
function decodeBc4Channel(block: Uint8Array, start: number, pixels: Uint8Array, width: number, height: number,
  x0: number, y0: number, channel: number, palette: Uint8Array): void {
  const {
    bcBlockEdge, bc4HighSteps, bc4LowSteps, bc4SelectorMask, bc4SelectorBits,
    bc4EndpointBytes, bc5ChannelCount, maxByteValue,
  } = TEXTURE_CONFIG;
  const a = block[start]!;
  const b = block[start + 1]!;
  palette[0] = a;
  palette[1] = b;
  const steps = a > b ? bc4HighSteps : bc4LowSteps;
  for (let i = 1; i < steps; i++) palette[i + 1] = Math.round(((steps - i) * a + i * b) / steps);
  if (a <= b) {
    palette[6] = 0;
    palette[7] = maxByteValue;
  }
  for (let y = 0; y < bcBlockEdge && y0 + y < height; y++) {
    // Four selectors per row, twelve bits spanning two bytes.
    const byte = start + bc4EndpointBytes + Math.floor(y * 1.5);
    let indices = (block[byte]! | (block[byte + 1]! << 8)) >> ((y % 2) * bcBlockEdge);
    for (let x = 0; x < bcBlockEdge && x0 + x < width; x++) {
      pixels[((y0 + y) * width + x0 + x) * bc5ChannelCount + channel] = palette[indices & bc4SelectorMask]!;
      indices >>= bc4SelectorBits;
    }
  }
}

/** One RG8 upload per model and renderer when the native RGTC format is unavailable. */
export function createBc5Fallback(texture: AssetTexture): DataTexture {
  const { bcBlockEdge, bc4PaletteSize, bc5BlockBytes, bc5ChannelBytes, bc5ChannelCount } = TEXTURE_CONFIG;
  const palette = new Uint8Array(bc4PaletteSize);
  const mips = texture.mips.map(({ data, width, height }) => {
    const pixels = new Uint8Array(width * height * bc5ChannelCount);
    let block = 0;
    for (let y = 0; y < height; y += bcBlockEdge) {
      for (let x = 0; x < width; x += bcBlockEdge) {
        decodeBc4Channel(data, block, pixels, width, height, x, y, 0, palette);
        decodeBc4Channel(data, block + bc5ChannelBytes, pixels, width, height, x, y, 1, palette);
        block += bc5BlockBytes;
      }
    }
    return { width, height, data: pixels };
  });
  const base = mips[0]!;
  const raw = new DataTexture(base.data, base.width, base.height, RGFormat);
  raw.mipmaps = mips;
  configureTexture(raw, mips.length, false, TEXTURE_WRAP_MODE.repeat);
  return raw;
}

/** Linear HDR faces, listed +X -X +Y -Y +Z -Z within each level, in GL's order and orientation. */
export function createCubeTexture({ size, mips }: MapBackdrop): Texture {
  const { cubeFaceCount } = TEXTURE_CONFIG;
  const faces = Array.from({ length: cubeFaceCount }, (_, face) => ({
    width: size,
    height: size,
    mipmaps: mips.map((level, index) => {
      const edge = size >> index;
      const bytes = level.length / cubeFaceCount;
      return { width: edge, height: edge, data: level.subarray(face * bytes, (face + 1) * bytes) };
    }),
  }));
  const texture = new CompressedCubeTexture(faces, RGB_BPTC_UNSIGNED_Format);
  // Three's CompressedCubeTexture stores faces on `.image` (without CubeTexture's
  // `.images` getter) and leaves `.mipmaps` undefined; WebGPURenderer reads both
  // `.images[0]` (for dimensions) and `.mipmaps` (for compressed uploads, adding 1 level).
  Object.defineProperty(texture, 'images', { value: faces, configurable: true, writable: true });
  const maxMipmaps = Math.max(1, Math.floor(Math.log2(Math.max(2, size))));
  texture.mipmaps = mips.slice(0, maxMipmaps).map((level, index) => {
    const edge = Math.max(1, size >> index);
    return { width: edge, height: edge, data: level };
  });
  texture.colorSpace = NoColorSpace;
  texture.magFilter = LinearFilter;
  texture.minFilter = mips.length > 1 ? LinearMipmapLinearFilter : LinearFilter;
  texture.generateMipmaps = false;
  texture.needsUpdate = true;
  return texture;
}
