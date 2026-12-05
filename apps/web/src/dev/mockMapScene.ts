/**
 * Synthetic VMSC v13 for browser development. Everything
 * is drawn in code: a flat floor at z = 0 for the mock replay players, a wall
 * and three boxes, a cutout fence, floor overlays in every blend mode, one
 * surface per layer-blend kind, a pool, an atlas animation, a scrolling panel,
 * baked lighting, a 3D skybox and a sky cube.
 */
import { crc32 } from '../data/compressedBinary';
import type { MapAffine, MapAlphaMode, MapTextureEncoding } from '../data/mapSceneBinary';

type Point = readonly [number, number, number];
type Rgb = readonly [number, number, number];
type Rgba = readonly [number, number, number, number];
type Face = readonly [Point, Point, Point, Point];
/** One value for each corner of a face, in its corner order. */
type Corners = readonly [Rgba, Rgba, Rgba, Rgba];
interface Level { readonly width: number; readonly height: number; readonly data: Uint8Array }
interface Image { readonly encoding: MapTextureEncoding; readonly mips: readonly Level[] }

/** A power-of-two grid, so the floor at z = 0 and whole units stay exact. */
const ORIGIN: Point = [-2048, -2048, 0];
const STEP = 1 / 8;
const UV_STEP = 1 / 1024;
/** The skybox map is small and has its own grid. */
const SKY_ORIGIN: Point = [-512, -512, -64];
const SKY_STEP = 1 / 64;
/** The stored lightmap coordinates span this much of the atlas. */
const LIGHTMAP_SCALE = 1.25;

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

/** The 10-bit endpoint that an unsigned BC6H block decodes to about `linear`. */
function bc6hEndpoint(linear: number): number {
  const exponent = Math.floor(Math.log2(linear));
  const half = ((exponent + 15) << 10) | Math.floor((linear / 2 ** exponent - 1) * 1024);
  return Math.max(1, Math.min(1022, Math.round((half * 64 / 31 - 32) / 64)));
}

/** One colour per block: mode 11 with both endpoints equal and every index 0. */
function bc6hBlock(colour: Rgb): Uint8Array {
  const [r, g, b] = colour.map((value) => BigInt(bc6hEndpoint(value))) as [bigint, bigint, bigint];
  let bits = 3n | (r << 5n) | (g << 15n) | (b << 25n) | (r << 35n) | (g << 45n) | (b << 55n);
  return Uint8Array.from({ length: 16 }, () => {
    const byte = Number(bits & 255n);
    bits >>= 8n;
    return byte;
  });
}

/** A single level of `size` texels, one block per call of `block` with the block centre. */
function blocks(encoding: 'bc4' | 'bc6h', size: number, block: (u: number, v: number) => Uint8Array): Image {
  const side = size / 4;
  const data: number[] = [];
  for (let y = 0; y < side; y += 1) for (let x = 0; x < side; x += 1) data.push(...block((x + 0.5) / side, (y + 0.5) / side));
  return { encoding, mips: [{ width: size, height: size, data: Uint8Array.from(data) }] };
}

const edge = (u: number, v: number, width: number) => Math.min(u, v, 1 - u, 1 - v) < width;
const radius = (u: number, v: number) => Math.hypot(u - 0.5, v - 0.5) * 2;
const fade = (u: number, v: number) => Math.round(255 * Math.max(0, Math.min(1, (1 - radius(u, v)) * 3)));
const wave = (turns: number) => Math.sin(turns * Math.PI * 2);

const ground = paint(128, (u, v) => {
  if (edge(u, v, 0.02)) return [128, 114, 90, 255];
  const grain = ((Math.floor(u * 16) * 7 + Math.floor(v * 16) * 13) % 5) * 5;
  return [178 + grain, 160 + grain, 124 + grain, 255];
});
/* Shallow tile relief. Smooth faces and rough grout use the same normal/roughness map. */
const tileRelief = paint(64, (u, v) => [
  128 + Math.round(12 * wave(u)), 128 + Math.round(12 * wave(v)), edge(u, v, 0.08) ? 225 : 110, 255,
]);
const tileOcclusion = maskOf(paint(64, (u, v) => [edge(u, v, 0.08) ? 150 : 255, 0, 0, 255]));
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
const moss = paint(32, (u, v) => [86, 112, 62 + Math.round(24 * wave(u * 3) * wave(v * 3)), 255]);
/* Height in red, tint mask in green. */
const heights = paint(32, (u, v) => [128 + Math.round(100 * wave(u * 2) * wave(v * 2)), 255, 0, 255]);
const variation = paint(32, (u, v) => {
  const value = 188 + Math.round(40 * wave(u) * wave(v));
  return [value, value, value, 255];
});
const blendNoise = maskOf(paint(32, (u, v) => [128 + Math.round(110 * wave(u * 4) * wave(v * 3)), 0, 0, 255]));
const waves = paint(32, (u, v) => [128 + Math.round(48 * wave(u * 2 + v)), 128 + Math.round(48 * wave(v * 2)), 148 + Math.round(80 * wave(u + v)), 255]);
const debris = paint(32, (u, v) => [104, 116, 66, Math.round(127 + 120 * wave(u * 3) * wave(v * 3))]);
/* Four frames in a 2x2 atlas: a flame of growing height. */
const flame = paint(64, (u, v) => {
  const frame = Math.floor(v * 2) * 2 + Math.floor(u * 2);
  const x = (u * 2) % 1 - 0.5;
  const y = 1 - ((v * 2) % 1);
  const lit = Math.abs(x) < 0.3 * (1 - y) && y < 0.4 + frame * 0.17;
  return [255, 150 + frame * 25, 40, lit ? 255 : 0];
});
const stencil = paint(32, (u, v) => Math.abs(radius(u, v) - 0.5) < 0.15 ? [60, 60, 70, 255] : [255, 255, 255, 255]);
const stripes = paint(32, (u) => Math.floor(u * 4) % 2 === 0 ? [70, 150, 190, 255] : [200, 225, 235, 255]);
/* Warm towards +u, and shadowed in patches; the floor maps u = x and v = -y. */
const irradiance = blocks('bc6h', 64, (u, v) => bc6hBlock([0.18 + 0.35 * u, 0.22 + 0.2 * u, 0.36 - 0.1 * v]));
const sunShadow = blocks('bc4', 64, (u, v) => {
  const shadowed = Math.hypot(u - 0.53, v - 0.48) < 0.07 || (Math.abs(u - 0.5) < 0.14 && Math.abs(v - 0.41) < 0.03);
  return Uint8Array.of(shadowed ? 255 : 0, shadowed ? 255 : 0, 0, 0, 0, 0, 0, 0);
});

const TEXTURES = [ground, blockBricks(), crate, panel, panelMask, fence, siteMarker, smudge, wear, glow,
  moss, heights, variation, blendNoise, waves, debris, flame, stencil, stripes, irradiance, sunShadow, tileRelief, tileOcclusion];

/* ── materials ────────────────────────────────────────────────────────── */

const material = (texture: number | null, alpha: MapAlphaMode = 'opaque', extra: object = {}) => ({
  texture, tintMask: null, alpha, alphaCutoff: alpha === 'cutout' ? 0.5 : 0, opacity: 1, twoSided: false,
  uvScale: [1, 1], uvOffset: [0, 0], unlit: alpha === 'additive' || alpha === 'multiply' || alpha === 'mod2x',
  scroll: [0, 0], animation: null, blend: null, water: null, surfaceLayers: [], ...extra,
});

const IDENTITY: MapAffine = [1, 0, 0, 0, 1, 0];
const SAME_COLOUR = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0];
const layer = (texture: number, uvSet: 0 | 1 | 2, vertexColorMode: 0 | 1 | 2 = 0) => ({
  texture, height: 11, uvSet, uv: IDENTITY, correct: null, tinted: SAME_COLOUR, tintMask: [1, 1], modelTint: true, vertexColorMode,
  heightScale: 1, heightZero: 0.5, softness: 0.1, maskWithHeight: 0, underlying: 1, colorOverlay: 0, colorReplace: 1, facing: null,
});

const MATERIALS = [
  material(0, 'opaque', { surfaceLayers: [{
    normalRoughness: 21, normalUv: IDENTITY, normalUvSet: 1,
    occlusion: 22, occlusionChannel: 'r', occlusionUv: IDENTITY, occlusionUvSet: 1,
  }] }),
  material(1),
  material(2),
  material(3, 'opaque', { tintMask: 4 }),
  material(null),
  material(5, 'cutout', { twoSided: true }),
  material(6, 'blend', { opacity: 0.9 }),
  material(7, 'multiply'),
  material(8, 'mod2x'),
  material(9, 'additive'),
  material(0, 'opaque', { blend: {
    kind: 'height', newBlending: false, colorTint: [1, 1, 1], modelTintAmount: 1,
    layers: [layer(0, 1, 1), layer(10, 1), layer(1, 0)],
    overlay: { texture: 12, uvSet: 2, uv: IDENTITY, layerStrength: [1, 1, 1], maskStrength: [0, 0, 0], darkness: 0.5, brightness: 0.5 },
  } }),
  material(1, 'opaque', { blend: {
    kind: 'mask', layer2: 10, layer1Uv: IDENTITY, layer2Uv: [1.5, 0, 0, 0, 1.5, 0], tint1: [1, 1, 1], tint2: [1, 1, 1],
    mask: { texture: 13, channel: 'r', uv: IDENTITY, softness: { source: 'constant', value: 0.2 },
      border: { offset: 0.1, softness: 0.2, strength: 0.6, tint: [0.3, 0.4, 0.2] } },
  } }),
  material(2, 'opaque', { blend: { kind: 'decal', texture: 17, multiply: true } }),
  material(null, 'blend', { water: {
    waves: 14, debris: 15, depth: 40, maxDepth: 1, fogColor: [0.48, 0.45, 0.23], fogStrength: 4, decayColor: [0.44, 0.88, 0.96],
    shader: {
      kind: 'fancy', wavesHeightOffset: 1.5, wavesNormalJitter: 0.1, reflectionDistanceEffect: 0.25,
      edgeShapeEffect: 1, edgeHardness: 10, debrisWobble: 1, debrisOilyness: 0.1, cubeIntensity: 1, environmentBrightness: 1,
      cubeRoughness: [0.25, 0.25], triplanarCaustics: false, specularNormalMultiple: 2, specularBloomThreshold: 0.7, specularBloomStrength: 100, ssr: null,
    },
    planeOffset: 0, glossiness: 0.75, decayStrength: 2, fogShadowStrength: 0.5, darkening: 0.8, waveScale: [24, 16], direction: 1.5, speed: 0.8, iterations: 3,
    frequencyWeights: [0.15, 0.3, 0.2], phaseOffset: 0.4, sharpness: 0.6, normalStrength: 1, roughness: [0.2, 0.8],
    debrisRange: [0, 0.8], debrisScale: 200, debrisSharpness: 10, debrisReflectance: 0.1, debrisTint: [1, 1, 1],
    reflectance: 0.1, fresnelExponent: 5, specularPower: 300,
  } }),
  material(16, 'additive', { twoSided: true, animation: { grid: [2, 2], frames: 4, frameSeconds: 0.1, offsetSeconds: 0 } }),
  material(18, 'opaque', { scroll: [0.25, 0] }),
];

const LIGHTING = {
  sunDirection: [-0.372, 0.335, 0.866].map((value, _, all) => value / Math.hypot(...all)),
  sunColor: [3, 2.21, 1.35],
  colorCorrection: null,
  exposure: { enabled: false, min: 0.8, max: 0.8, speedUp: 1, speedDown: 2, biasScale: 1, compensation: 1, metering: null },
  bloom: { addStrength: 0, screenStrength: 0.1261, blurStrength: 0,
    threshold: 1.055, thresholdWidth: 1.661, weights: [0.151085, 0.151085, 0.151085, 0.151085, 0.395662],
    tints: Array.from({ length: 5 }, () => [1, 1, 1]) },
  // Nearly linear, as on several shipped maps.
  tonemap: { scale: 2.24, shoulder: 0, linearStrength: 0.001, linearAngle: 0.001, toeStrength: 1, toeNum: 1, toeDen: 1, white: 2 ** 1.5 },
  lightmap: { irradiance: 19, shadow: 20, shadowMask: [1, 0, 0, 0], uvScale: [LIGHTMAP_SCALE, LIGHTMAP_SCALE] },
};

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

const floorSquare = (x: number, y: number, half: number, z = 0): Face =>
  [[x - half, y - half, z], [x + half, y - half, z], [x + half, y + half, z], [x - half, y + half, z]];

/** A wall facing -Y, standing on the floor. */
const wall = (x0: number, x1: number, y: number, height: number): Face => [[x0, y, 0], [x1, y, 0], [x1, y, height], [x0, y, height]];

interface BatchSource {
  readonly material: number;
  readonly faces: readonly Face[];
  /** World units covered by one repetition; null stretches the texture over each face. */
  readonly tile: number | null;
  readonly tint?: Rgba;
  readonly overlay?: number;
  /** Weights and painted colour of each face's corners. */
  readonly weights?: Corners;
  readonly colors?: Corners;
  /** A second coordinate set stretching once over each face. */
  readonly second?: boolean;
  /** Lit by the lightmap, which the whole floor plan maps onto. */
  readonly lightmapped?: boolean;
}

const BATCHES: readonly BatchSource[] = [
  { material: 0, faces: [floorSquare(0, 0, 2048)], tile: 256, lightmapped: true },
  { material: 1, faces: box([-512, 256, 0], [512, 288, 192]), tile: 96 },
  { material: 4, faces: box([-512, 256, 192], [512, 288, 208]), tile: 64, tint: [92, 112, 132, 255] },
  { material: 2, faces: box([-192, -128, 0], [64, 128, 96]), tile: null },
  { material: 3, faces: box([256, -512, 0], [512, -256, 160]), tile: null, tint: [190, 66, 52, 255] },
  { material: 5, faces: [wall(-1300, -700, -1000, 112)], tile: 112 },
  { material: 6, faces: [floorSquare(-700, -780, 176)], tile: null, overlay: 1 },
  { material: 7, faces: [floorSquare(-200, -760, 200)], tile: null, overlay: 2 },
  { material: 8, faces: [floorSquare(100, -950, 200)], tile: null, overlay: 3 },
  { material: 9, faces: [floorSquare(-1150, -380, 220)], tile: null, overlay: 4 },
  { material: 10, faces: [wall(700, 1100, 600, 192)], tile: 192, second: true, tint: [255, 236, 214, 255],
    weights: [[0, 0, 0, 0], [255, 0, 0, 0], [255, 255, 0, 0], [0, 255, 0, 0]],
    colors: [[255, 255, 255, 255], [255, 255, 255, 255], [180, 140, 110, 255], [255, 255, 255, 255]] },
  { material: 11, faces: [wall(1150, 1550, 600, 192)], tile: 192,
    weights: [[0, 0, 0, 255], [255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 0, 255]] },
  { material: 12, faces: box([-1000, 600, 0], [-840, 760, 160]), tile: null, second: true },
  { material: 13, faces: [floorSquare(900, -900, 220, 8)], tile: null,
    weights: [[40, 0, 0, 0], [200, 0, 0, 0], [200, 0, 255, 0], [40, 0, 255, 0]] },
  { material: 14, faces: [wall(-1300, -1200, 500, 128)], tile: null },
  { material: 15, faces: [wall(-1150, -950, 500, 96)], tile: 96 },
];

/** Distant buildings around the sky camera, in sky space. */
const SKY_BATCHES: readonly BatchSource[] = [
  { material: 4, tile: 64, tint: [170, 150, 130, 255],
    faces: [box([200, -60, 0], [240, 20, 70]), box([-260, 40, 0], [-220, 90, 110]), box([-40, 210, 0], [60, 250, 55]), box([30, -270, 0], [80, -230, 90])].flat() },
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

  const batch = (source: BatchSource, origin: Point, step: number) => {
    const positions: number[] = [];
    const uvs: number[] = [];
    const indices: number[] = [];
    const lightmapUvs: number[] = [];
    const light: number[] = [];
    for (const face of source.faces) {
      const first = positions.length / 3;
      const side = (from: Point, to: Point) => Math.hypot(...from.map((value, axis) => to[axis]! - value));
      const u = source.tile === null ? 1 : side(face[0], face[1]) / source.tile;
      const v = source.tile === null ? 1 : side(face[0], face[3]) / source.tile;
      face.forEach((point) => positions.push(...point.map((value, axis) => Math.round((value - origin[axis]!) / step))));
      // Texture origin is the top left, so the bottom corners take the larger v.
      for (const uv of [[0, v], [u, v], [u, 0], [0, 0]]) uvs.push(...uv.map((value) => Math.round(value / UV_STEP)));
      indices.push(first, first + 1, first + 2, first, first + 2, first + 3);
      // Flat faces see more of the sky; those turned from the sun miss it.
      const flat = face.every((point) => point[2] === face[0][2]);
      const [a, b] = [face[1], face[3]].map((corner) => corner.map((value, axis) => value - face[0][axis]!)) as [number[], number[]];
      const normal = [a[1]! * b[2]! - a[2]! * b[1]!, a[2]! * b[0]! - a[0]! * b[2]!, a[0]! * b[1]! - a[1]! * b[0]!];
      const sunlit = normal.reduce((sum, value, axis) => sum + value * LIGHTING.sunDirection[axis]!, 0) > 0;
      face.forEach(([x, y]) => {
        lightmapUvs.push(...[(x + 2048) / 4096, (2048 - y) / 4096].map((value) => Math.round(value / LIGHTMAP_SCALE * 65_535)));
        light.push(...(flat ? [80, 86, 104] : [70, 70, 76]), sunlit ? 255 : 0);
      });
    }
    const vertexCount = positions.length / 3;
    const each = (values: Rgba | Corners): number => append(Uint8Array.from(
      Array.from({ length: vertexCount }, (_, vertex) => typeof values[0] === 'number' ? values as Rgba : (values as Corners)[vertex % 4]!).flat(),
    ));
    const unlit = MATERIALS[source.material]!.unlit;
    return {
      material: source.material,
      overlay: source.overlay !== undefined,
      order: source.overlay ?? 0,
      vertexCount,
      indexCount: indices.length,
      sections: [],
      uvOrigin: [0, 0],
      uvStep: [UV_STEP, UV_STEP],
      positions: append(Uint16Array.from(positions)),
      uvs: append(Uint16Array.from(uvs)),
      uvs2: source.second
        ? { origin: [0, 0], step: [UV_STEP, UV_STEP], offset: append(Uint16Array.from(
          Array.from({ length: vertexCount / 4 }, () => [0, 1, 1, 1, 1, 0, 0, 0]).flat().map((value) => value / UV_STEP),
        )) }
        : null,
      tints: source.tint === undefined ? null : each(source.tint),
      paint: source.weights === undefined ? null : each(source.weights),
      colors: source.colors === undefined ? null : each(source.colors),
      lightmapUvs: !unlit && source.lightmapped ? append(Uint16Array.from(lightmapUvs)) : null,
      light: unlit ? null : append(Uint8Array.from(light)),
      indices: append(Uint16Array.from(indices)),
    };
  };

  const batches = BATCHES.map((source) => batch(source, ORIGIN, STEP));
  const sky = {
    reference: [0, 0, 0],
    camera: { origin: [0, 0, 0], scale: 16 },
    sunDirection: LIGHTING.sunDirection,
    sunColor: LIGHTING.sunColor,
    position: { origin: SKY_ORIGIN, step: [SKY_STEP, SKY_STEP, SKY_STEP] },
    effects: { layers: [] }, effectTextures: {}, ambient: { emitters: [], ropes: [], wind: null },
    batches: SKY_BATCHES.map((source) => batch(source, SKY_ORIGIN, SKY_STEP)),
  };
  // Faces +X -X +Y -Y +Z -Z of a Z-up cube: blue overhead, brown underfoot, and
  // each side a little different, so that the orientation can be told.
  const faces: readonly Rgb[] = [[0.5, 0.55, 0.65], [0.3, 0.4, 0.6], [0.6, 0.6, 0.6], [0.4, 0.5, 0.55], [0.15, 0.25, 0.55], [0.12, 0.09, 0.06]];
  const backdrop = {
    size: 16,
    mips: [16, 8, 4].map((size) => {
      const data = Uint8Array.from(faces.flatMap((colour) => Array.from({ length: (size / 4) ** 2 }, () => [...bc6hBlock(colour)]).flat()));
      return { offset: append(data), length: data.length };
    }),
    intensity: [1, 1, 1],
    yaw: 0,
  };

  const actorLighting = {
    origin: [-1500, -1500, -256], step: 3000, dimensions: [2, 2, 2],
    data: append(Uint8Array.from([
      96, 105, 114, 120, 107, 110, 117, 220, 96, 105, 114, 120, 107, 110, 117, 220,
      96, 105, 114, 120, 107, 110, 117, 220, 96, 105, 114, 120, 107, 110, 117, 220,
    ])),
  };
  // A neutral synthetic split-sum table for the dev map.
  const environmentBrdf = append(Uint8Array.from({ length: 64 * 64 * 4 }, (_, i) => i % 4 === 3 ? 60 : 0));
  const encoder = new TextEncoder();
  let json = JSON.stringify({ position: { origin: ORIGIN, step: [STEP, STEP, STEP] }, textures, materials: MATERIALS.map((material, index) => ({
    ...material, alphaCutoffs: [],
    response: { effects: { selfIllum: null, foliage: null, waterFoamCaustics: null }, metalness: 0, reflectance: 0.04, metalnessTexture: false, glass: null, parallax: null, waterRefractionLimit: index === 13 ? 0.1 : null, detail: index === 10 ? [{
      layer: 0, color: null, normal: 21, mask: null, mode: 'environment',
      uv: [4, 0, 0, 0, 4, 0], uvSet: 1, maskUvSet: 1, strength: 0.5,
      blendFactor: 1, blendToFull: 0, gamma22: false, tint: [1, 1, 1],
    }] : index === 0 ? [{
      layer: 0, color: 12, normal: null, mask: null, mode: 'lightmapped',
      uv: [4, 0, 0, 0, 4, 0], uvSet: 1, maskUvSet: 1, strength: 1,
      blendFactor: 0.25, blendToFull: 0, gamma22: false, tint: [1, 1, 1],
    }] : [] },
  })), batches, dynamic_props: [],
    lighting: { ...LIGHTING, lightmap: { ...LIGHTING.lightmap, directional: null }, localIbl: null, fog: { gradient: null, cubemap: null } }, actor_lighting: actorLighting, has_light_probes: false, sky, backdrop, environment_brdf: environmentBrdf,
    baked_local_lights: [], foliage_volumes: [], ambient: { emitters: [], ropes: [], wind: null } });
  json += ' '.repeat((4 - (encoder.encode(json).length % 4)) % 4);
  const manifest = encoder.encode(json);

  const output = new Uint8Array(16 + manifest.length + length);
  output.set(encoder.encode('VMSC'));
  output.set(manifest, 16);
  let offset = 16 + manifest.length;
  for (const part of parts) { output.set(part, offset); offset += part.length; }
  const header = new DataView(output.buffer);
  header.setUint32(4, 13, true);
  header.setUint32(8, manifest.length, true);
  header.setUint32(12, crc32(output.subarray(16)), true);
  return output.buffer;
}
