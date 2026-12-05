/** Texel and block encoders of the synthetic map scene: images drawn in code, never production data. */
import type { MapTextureEncoding } from '../data/vmsc/textures';

export type Rgb = readonly [number, number, number];
export type Rgba = readonly [number, number, number, number];
interface Level { readonly width: number; readonly height: number; readonly data: Uint8Array }
export interface Image { readonly encoding: MapTextureEncoding; readonly mips: readonly Level[] }

/** Draws in unit coordinates and box-filters down to the 4x4 a shipped chain ends at. */
export function paint(size: number, colour: (u: number, v: number) => Rgba, levels = Infinity): Image {
  const base = new Uint8Array(size * size * 4);
  for (let y = 0; y < size; y += 1) for (let x = 0; x < size; x += 1) base.set(colour((x + 0.5) / size, (y + 0.5) / size), (y * size + x) * 4);
  const mips: Level[] = [{ width: size, height: size, data: base }];
  for (let width = size / 2; width >= 4 && mips.length < levels; width /= 2) {
    const above = mips.at(-1)!;
    const data = new Uint8Array(width * width * 4);
    for (let index = 0; index < data.length; index += 1) {
      const pixel = index >> 2;
      const x = (pixel % width) * 2;
      const y = Math.floor(pixel / width) * 2;
      const at = (dx: number, dy: number) => above.data[((y + dy) * above.width + x + dx) * 4 + (index & 3)]!;
      data[index] = Math.round((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4);
    }
    mips.push({ width, height: width, data });
  }
  return { encoding: 'rgba8', mips };
}

/** Copy of a painted image's red channel, or of its red and green. */
export function maskOf(image: Image, channels: 1 | 2 = 1): Image {
  return {
    encoding: channels === 1 ? 'r8' : 'rg8',
    mips: image.mips.map(({ width, height, data }) => ({ width, height, data: data.filter((_, index) => index % 4 < channels) })),
  };
}

/**
 * BC1 with one solid colour per 4x4 block, in a 16 / 8 / 4 chain: the real
 * maps' compressed, incomplete chains take the same upload path.
 */
export function blockBricks(): Image {
  const colours: readonly Rgba[] = [[176, 128, 96, 255], [150, 104, 78, 255], [196, 150, 112, 255]];
  const mips = [16, 8, 4].map((size): Level => {
    const blocks = size / 4;
    const data = new Uint8Array(blocks * blocks * 8);
    const view = new DataView(data.buffer);
    for (let y = 0; y < blocks; y += 1) for (let x = 0; x < blocks; x += 1) {
      const [r, g, b] = colours[blocks === 1 ? 0 : (x + y * 2) % colours.length]!;
      const rgb565 = ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3);
      // Both endpoints equal and every index 0.
      view.setUint16((y * blocks + x) * 8, rgb565, true);
      view.setUint16((y * blocks + x) * 8 + 2, rgb565, true);
    }
    return { width: size, height: size, data };
  });
  return { encoding: 'bc1', mips };
}

/** The 10-bit endpoint that an unsigned BC6H block decodes to about `linear`. */
function bc6hEndpoint(linear: number): number {
  const exponent = Math.floor(Math.log2(linear));
  const half = ((exponent + 15) << 10) | Math.floor((linear / 2 ** exponent - 1) * 1024);
  return Math.max(1, Math.min(1022, Math.round((half * 64 / 31 - 32) / 64)));
}

/** One colour per block: mode 11 with both endpoints equal and every index 0. */
export function bc6hBlock(colour: Rgb): Uint8Array {
  const [r, g, b] = colour.map((value) => BigInt(bc6hEndpoint(value))) as [bigint, bigint, bigint];
  let bits = 3n | (r << 5n) | (g << 15n) | (b << 25n) | (r << 35n) | (g << 45n) | (b << 55n);
  return Uint8Array.from({ length: 16 }, () => {
    const byte = Number(bits & 255n);
    bits >>= 8n;
    return byte;
  });
}

/** One linear value per block: both endpoints equal and every index 0. */
export const bc4Block = (value: number): Uint8Array => Uint8Array.of(value, value, 0, 0, 0, 0, 0, 0);

/** A BC1 block of one sRGB colour, given in linear light: both endpoints equal and every index 0. */
export function bc1Block([r, g, b]: Rgb): Uint8Array {
  const encode = (linear: number) => linear <= 0.0031308 ? linear * 12.92 : 1.055 * linear ** (1 / 2.4) - 0.055;
  const rgb565 = (Math.round(encode(r) * 31) << 11) | (Math.round(encode(g) * 63) << 5) | Math.round(encode(b) * 31);
  return Uint8Array.from([rgb565 & 255, rgb565 >> 8, rgb565 & 255, rgb565 >> 8, 0, 0, 0, 0]);
}

/** A single level of `size` texels, one block per call of `block` with the block centre. */
export function blocks(encoding: 'bc4' | 'bc5' | 'bc6h', size: number, block: (u: number, v: number) => Uint8Array): Image {
  const side = size / 4;
  const data: number[] = [];
  for (let y = 0; y < side; y += 1) for (let x = 0; x < side; x += 1) data.push(...block((x + 0.5) / side, (y + 0.5) / side));
  return { encoding, mips: [{ width: size, height: size, data: Uint8Array.from(data) }] };
}

export const edge = (u: number, v: number, width: number) => Math.min(u, v, 1 - u, 1 - v) < width;
export const radius = (u: number, v: number) => Math.hypot(u - 0.5, v - 0.5) * 2;
export const fade = (u: number, v: number) => Math.round(255 * Math.max(0, Math.min(1, (1 - radius(u, v)) * 3)));
export const wave = (turns: number) => Math.sin(turns * Math.PI * 2);
