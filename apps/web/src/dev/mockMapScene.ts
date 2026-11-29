/**
 * Synthetic VMSC v1 for browser development, never production data. Everything
 * is drawn in code: a flat floor at z = 0 for the mock replay players, a wall
 * and three boxes, a cutout fence, and floor overlays in every blend mode.
 */
import { crc32 } from '../data/compressedBinary';
import type { MapAlphaMode, MapTextureEncoding } from '../data/mapSceneBinary';

type Point = readonly [number, number, number];
type Rgba = readonly [number, number, number, number];
type Face = readonly [Point, Point, Point, Point];
interface Level { readonly width: number; readonly height: number; readonly data: Uint8Array }
interface Image { readonly encoding: MapTextureEncoding; readonly mips: readonly Level[] }

/** A power-of-two grid, so the floor at z = 0 and whole units stay exact. */
const ORIGIN: Point = [-2048, -2048, 0];
const STEP = 1 / 8;
const UV_STEP = 1 / 1024;

/* ── textures ─────────────────────────────────────────────────────────── */

/** Draws in unit coordinates and box-filters down to the 4x4 a shipped chain ends at. */
function paint(size: number, colour: (u: number, v: number) => Rgba, levels = Infinity): Image {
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

/** Single-channel copy of a painted image's red channel. */
function maskOf(image: Image): Image {
  return { encoding: 'r8', mips: image.mips.map(({ width, height, data }) => ({ width, height, data: data.filter((_, index) => index % 4 === 0) })) };
}

/**
 * BC1 with one solid colour per 4x4 block, in a 16 / 8 / 4 chain: the real
 * maps' compressed, incomplete chains take the same upload path.
 */
function blockBricks(): Image {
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

const edge = (u: number, v: number, width: number) => Math.min(u, v, 1 - u, 1 - v) < width;
const radius = (u: number, v: number) => Math.hypot(u - 0.5, v - 0.5) * 2;
const fade = (u: number, v: number) => Math.round(255 * Math.max(0, Math.min(1, (1 - radius(u, v)) * 3)));

const ground = paint(128, (u, v) => {
  if (edge(u, v, 0.02)) return [128, 114, 90, 255];
  const grain = ((Math.floor(u * 16) * 7 + Math.floor(v * 16) * 13) % 5) * 5;
  return [178 + grain, 160 + grain, 124 + grain, 255];
});
const crate = paint(64, (u, v) => edge(u, v, 0.1) || Math.abs(u - v) < 0.06
  ? [98, 68, 40, 255]
  : Math.floor(v * 4) % 2 === 0 ? [164, 120, 70, 255] : [146, 104, 60, 255]);
const panel = paint(64, (u, v) => edge(u, v, 0.14) ? [150, 154, 158, 255] : [226, 226, 222, 255]);
/* Painted inside the frame only, so the tint mask is visible as a mask. */
const panelMask = maskOf(paint(64, (u, v) => edge(u, v, 0.14) ? [0, 0, 0, 255] : [255, 0, 0, 255]));
const fence = paint(32, (u, v) => {
  const wire = Math.abs(((u + v) * 4) % 1 - 0.5) > 0.36 || Math.abs(((u - v + 1) * 4) % 1 - 0.5) > 0.36 || v < 0.08;
  return [70, 78, 86, wire ? 255 : 0];
}, 2);
const siteMarker = paint(64, (u, v) => {
  const r = radius(u, v);
  const letter = Math.abs(v - 0.58) < 0.04 && Math.abs(u - 0.5) < 0.14
    || Math.abs(Math.abs(u - 0.5) - (v - 0.28) * 0.42) < 0.045 && v > 0.28 && v < 0.74;
  return [214, 64, 48, (r > 0.8 && r < 0.96) || letter ? 235 : 0];
});
const smudge = paint(32, (u, v) => [96, 84, 70, fade(u, v)]);
const wear = paint(32, (u, v) => {
  const value = (Math.floor(u * 4) + Math.floor(v * 4)) % 2 === 0 ? 176 : 80;
  return [value, value, value, fade(u, v)];
});
const glow = paint(32, (u, v) => [255, 196, 110, Math.round(fade(u, v) * 0.6)]);

const TEXTURES = [ground, blockBricks(), crate, panel, panelMask, fence, siteMarker, smudge, wear, glow];

const material = (texture: number | null, alpha: MapAlphaMode = 'opaque', extra: object = {}) => ({
  texture, tintMask: null, alpha, alphaCutoff: alpha === 'cutout' ? 0.5 : 0, opacity: 1, twoSided: false,
  uvScale: [1, 1], uvOffset: [0, 0], ...extra,
});
const MATERIALS = [
  material(0),
  material(1),
  material(2),
  material(3, 'opaque', { tintMask: 4 }),
  material(null),
  material(5, 'cutout', { twoSided: true }),
  material(6, 'blend', { opacity: 0.9 }),
  material(7, 'multiply'),
  material(8, 'mod2x'),
  material(9, 'additive'),
];

/* ── geometry ─────────────────────────────────────────────────────────── */

/** Corners run bottom-left, bottom-right, top-right, top-left as seen from outside (CCW). */
function box([x0, y0, z0]: Point, [x1, y1, z1]: Point): Face[] {
  return [
    [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
    [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]],
    [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
    [[x1, y1, z0], [x0, y1, z0], [x0, y1, z1], [x1, y1, z1]],
    [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
  ];
}

const floorSquare = (x: number, y: number, half: number): Face =>
  [[x - half, y - half, 0], [x + half, y - half, 0], [x + half, y + half, 0], [x - half, y + half, 0]];

interface BatchSource {
  readonly material: number;
  readonly faces: readonly Face[];
  /** World units covered by one repetition; null stretches the texture over each face. */
  readonly tile: number | null;
  readonly tint?: Rgba;
  readonly overlay?: number;
}

const BATCHES: readonly BatchSource[] = [
  { material: 0, faces: [floorSquare(0, 0, 2048)], tile: 256 },
  { material: 1, faces: box([-512, 256, 0], [512, 288, 192]), tile: 96 },
  { material: 4, faces: box([-512, 256, 192], [512, 288, 208]), tile: 64, tint: [92, 112, 132, 255] },
  { material: 2, faces: box([-192, -128, 0], [64, 128, 96]), tile: null },
  { material: 3, faces: box([256, -512, 0], [512, -256, 160]), tile: null, tint: [190, 66, 52, 255] },
  { material: 5, faces: [[[-1300, -1000, 0], [-700, -1000, 0], [-700, -1000, 112], [-1300, -1000, 112]]], tile: 112 },
  { material: 6, faces: [floorSquare(-700, -780, 176)], tile: null, overlay: 1 },
  { material: 7, faces: [floorSquare(-200, -760, 200)], tile: null, overlay: 2 },
  { material: 8, faces: [floorSquare(100, -950, 200)], tile: null, overlay: 3 },
  { material: 9, faces: [floorSquare(-1150, -380, 220)], tile: null, overlay: 4 },
];

/* ── container ────────────────────────────────────────────────────────── */

export function mockMapScene(): ArrayBuffer {
  const parts: Uint8Array[] = [];
  let length = 0;
  /** Appends a view's bytes on a 4-byte boundary and returns its offset. */
  const append = (data: Uint8Array | Uint16Array): number => {
    const offset = length;
    const bytes = new Uint8Array((data.byteLength + 3) & ~3);
    bytes.set(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
    parts.push(bytes);
    length += bytes.length;
    return offset;
  };

  const textures = TEXTURES.map(({ encoding, mips }) => ({
    encoding,
    mips: mips.map(({ width, height, data }) => ({ width, height, offset: append(data), length: data.length })),
  }));

  const batches = BATCHES.map((source) => {
    const positions: number[] = [];
    const uvs: number[] = [];
    const indices: number[] = [];
    for (const face of source.faces) {
      const first = positions.length / 3;
      const side = (from: Point, to: Point) => Math.hypot(...from.map((value, axis) => to[axis]! - value));
      const u = source.tile === null ? 1 : side(face[0], face[1]) / source.tile;
      const v = source.tile === null ? 1 : side(face[0], face[3]) / source.tile;
      face.forEach((point) => positions.push(...point.map((value, axis) => Math.round((value - ORIGIN[axis]!) / STEP))));
      // Texture origin is the top left, so the bottom corners take the larger v.
      for (const uv of [[0, v], [u, v], [u, 0], [0, 0]]) uvs.push(...uv.map((value) => Math.round(value / UV_STEP)));
      indices.push(first, first + 1, first + 2, first, first + 2, first + 3);
    }
    const vertexCount = positions.length / 3;
    return {
      material: source.material,
      overlay: source.overlay !== undefined,
      order: source.overlay ?? 0,
      vertexCount,
      indexCount: indices.length,
      uvOrigin: [0, 0],
      uvStep: [UV_STEP, UV_STEP],
      positions: append(Uint16Array.from(positions)),
      uvs: append(Uint16Array.from(uvs)),
      tints: source.tint === undefined ? null : append(Uint8Array.from(Array.from({ length: vertexCount }, () => source.tint!).flat())),
      indices: append(Uint16Array.from(indices)),
    };
  });

  const encoder = new TextEncoder();
  let json = JSON.stringify({ position: { origin: ORIGIN, step: [STEP, STEP, STEP] }, textures, materials: MATERIALS, batches });
  json += ' '.repeat((4 - (encoder.encode(json).length % 4)) % 4);
  const manifest = encoder.encode(json);

  const output = new Uint8Array(16 + manifest.length + length);
  output.set(encoder.encode('VMSC'));
  output.set(manifest, 16);
  let offset = 16 + manifest.length;
  for (const part of parts) { output.set(part, offset); offset += part.length; }
  const header = new DataView(output.buffer);
  header.setUint32(4, 1, true);
  header.setUint32(8, manifest.length, true);
  header.setUint32(12, crc32(output.subarray(16)), true);
  return output.buffer;
}
