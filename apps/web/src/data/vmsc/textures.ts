/** The texture list, and which slot may reference which of its entries. */
import { check, count, list, member, object, type BufferViews } from './fields';

const ENCODINGS = ['bc1', 'bc3', 'bc7', 'rgba8', 'r8', 'rg8', 'bc4', 'bc5', 'bc6h'] as const;
export type MapTextureEncoding = typeof ENCODINGS[number];

export interface MapTexture {
  readonly encoding: MapTextureEncoding;
  /** Largest first; the chain usually stops at 4x4 and is uploaded exactly as listed. */
  readonly mips: readonly { readonly width: number; readonly height: number; readonly data: Uint8Array }[];
}

/** Whether a texture of an encoding fits a slot. */
export type Slot = (encoding: MapTextureEncoding) => boolean;
export const colour: Slot = (encoding) => encoding === 'bc1' || encoding === 'bc3' || encoding === 'bc7' || encoding === 'rgba8';
/** Read from red; `rg8` and `bc5` also have green. */
export const mask: Slot = (encoding) => encoding === 'r8' || encoding === 'rg8' || encoding === 'bc4' || encoding === 'bc5';
export const colourOrMask: Slot = (encoding) => colour(encoding) || mask(encoding);

/** Bytes of one level, or of one cube face. A short or long mip would only surface as a GL error and a black surface. */
export function mipBytes(encoding: MapTextureEncoding, width: number, height: number): number {
  if (encoding === 'r8') return width * height;
  if (encoding === 'rg8') return width * height * 2;
  if (encoding === 'rgba8') return width * height * 4;
  return Math.ceil(width / 4) * Math.ceil(height / 4) * (encoding === 'bc1' || encoding === 'bc4' ? 8 : 16);
}

export function decodeTextures(value: unknown, views: BufferViews): MapTexture[] {
  return list(value).map((entry): MapTexture => {
    const texture = object(entry);
    const encoding = member(ENCODINGS, texture['encoding']);
    const mips = list(texture['mips']).map((level) => {
      const mip = object(level);
      const width = count(mip['width']);
      const height = count(mip['height']);
      const length = count(mip['length']);
      check(width > 0 && height > 0 && length === mipBytes(encoding, width, height));
      return { width, height, data: views.bytes(mip['offset'], length) };
    });
    check(mips.length > 0);
    return { encoding, mips };
  });
}

/**
 * Texture indices as the manifest's members name them. A material may name a BC7 shadow lightmap as a colour, or a
 * BC4 or BC5 one as a mask; the renderer makes a texture per index and wrap, so the lightmap's still clamps where the
 * material's repeats.
 */
export interface TextureRefs {
  /** A single-level atlas. */
  lightmap(value: unknown, accepts: Slot): number;
  reference(value: unknown, accepts: Slot): number;
}

export function createTextureRefs(textures: readonly MapTexture[]): TextureRefs {
  const reference = (value: unknown, accepts: Slot): number => {
    const index = count(value);
    check(index < textures.length && accepts(textures[index]!.encoding));
    return index;
  };
  return {
    lightmap: (value, accepts) => {
      const index = reference(value, accepts);
      check(textures[index]!.mips.length === 1);
      return index;
    },
    reference,
  };
}
