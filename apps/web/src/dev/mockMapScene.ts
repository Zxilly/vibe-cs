/**
 * Synthetic VMSC v8 for browser development, never production data. Everything
 * is drawn in code: a flat floor at z = 0 for the mock replay players, a wall
 * and three boxes, a smooth pillar, a cutout fence, a projected cutout grille
 * that keeps its back normals, foliage cards lit through in their albedo and in a colour-adjusted texture of their
 * own, floor overlays in every blend mode and fog mode, lit and unlit, a glass pane, one surface
 * per layer-blend kind, single height layers with and without a tint mask and
 * cut out, seam borders and bevels on both blend paths, a turned
 * texture, surfaces projected along the world axes, pools of every reflection
 * (an environment map, a flat colour, none, and the sky cube in the 3D skybox),
 * an atlas animation, a scrolling panel, self illuminated signs, a boosted effect
 * card drawn over everything, a colour-adjusted unlit overlay, a vertex-faded
 * crate, a translucent pane that writes depth, block-compressed and layer tint
 * masks, baked lighting, lights shaded at run time (one glinting off a pool), eye
 * adaptation, bloom, a vignette, a colour correction table, a 3D skybox with its
 * own gradient fog, a BC6H sky cube, and gradient and cubemap fog over a BC1 cube.
 */
import type { MapBorderMode } from '../data/vmsc/blends';
import type { MapAffine } from '../data/vmsc/fields';
import type { MapAlphaMode } from '../data/vmsc/materials';
import { bc1Block, bc4Block, bc6hBlock, blockBricks, blocks, edge, fade, maskOf, paint, radius, wave, type Image, type Rgb, type Rgba } from './mockMapSceneImages';
import { createVmscWriter, type VmscWriter } from './mockMapSceneWriter';

type Point = readonly [number, number, number];
type Face = readonly [Point, Point, Point, Point];
/** One value for each corner of a face, in its corner order. */
type Corners = readonly [Rgba, Rgba, Rgba, Rgba];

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

const TEXTURES: Image[] = [];
/** Lists a texture and returns its index. */
const addTexture = (image: Image): number => TEXTURES.push(image) - 1;

const GROUND = addTexture(paint(128, (u, v) => {
  if (edge(u, v, 0.02)) return [128, 114, 90, 255];
  const grain = ((Math.floor(u * 16) * 7 + Math.floor(v * 16) * 13) % 5) * 5;
  return [178 + grain, 160 + grain, 124 + grain, 255];
}));
const BRICKS = addTexture(blockBricks());
const CRATE = addTexture(paint(64, (u, v) => edge(u, v, 0.1) || Math.abs(u - v) < 0.06
  ? [98, 68, 40, 255]
  : Math.floor(v * 4) % 2 === 0 ? [164, 120, 70, 255] : [146, 104, 60, 255]));
const PANEL = addTexture(paint(64, (u, v) => edge(u, v, 0.14) ? [150, 154, 158, 255] : [226, 226, 222, 255]));
/* Painted inside the frame only, so the tint mask is visible as a mask. */
const PANEL_MASK = addTexture(maskOf(paint(64, (u, v) => edge(u, v, 0.14) ? [0, 0, 0, 255] : [255, 0, 0, 255])));
const FENCE = addTexture(paint(32, (u, v) => {
  const wire = Math.abs(((u + v) * 4) % 1 - 0.5) > 0.36 || Math.abs(((u - v + 1) * 4) % 1 - 0.5) > 0.36 || v < 0.08;
  return [70, 78, 86, wire ? 255 : 0];
}, 2));

/* Overlays. */
const SITE_MARKER = addTexture(paint(64, (u, v) => {
  const r = radius(u, v);
  const letter = Math.abs(v - 0.58) < 0.04 && Math.abs(u - 0.5) < 0.14
    || Math.abs(Math.abs(u - 0.5) - (v - 0.28) * 0.42) < 0.045 && v > 0.28 && v < 0.74;
  return [214, 64, 48, (r > 0.8 && r < 0.96) || letter ? 235 : 0];
}));
const SMUDGE = addTexture(paint(32, (u, v) => [96, 84, 70, fade(u, v)]));
const WEAR = addTexture(paint(32, (u, v) => {
  const value = (Math.floor(u * 4) + Math.floor(v * 4)) % 2 === 0 ? 176 : 80;
  return [value, value, value, fade(u, v)];
}));
const GLOW = addTexture(paint(32, (u, v) => [255, 196, 110, Math.round(fade(u, v) * 0.6)]));

/* Layer blends. */
const MOSS = addTexture(paint(32, (u, v) => [86, 112, 62 + Math.round(24 * wave(u * 3) * wave(v * 3)), 255]));
/* Height in red, tint mask in green. */
const HEIGHTS = addTexture(paint(32, (u, v) => [128 + Math.round(100 * wave(u * 2) * wave(v * 2)), 255, 0, 255]));
/* A tint mask on the raised stones only. */
const STONE_HEIGHTS = addTexture(paint(32, (u, v) => {
  const height = 128 + Math.round(110 * wave(u * 3) * wave(v * 2));
  return [height, height > 150 ? 255 : 0, 0, 255];
}));
const VARIATION = addTexture(paint(32, (u, v) => {
  const value = 188 + Math.round(40 * wave(u) * wave(v));
  return [value, value, value, 255];
}));
const BLEND_NOISE = addTexture(maskOf(paint(32, (u, v) => [128 + Math.round(110 * wave(u * 4) * wave(v * 3)), 0, 0, 255])));

/* Water. */
const WAVES = addTexture(paint(32, (u, v) => [128 + Math.round(48 * wave(u * 2 + v)), 128 + Math.round(48 * wave(v * 2)), 148 + Math.round(80 * wave(u + v)), 255]));
const DEBRIS = addTexture(paint(32, (u, v) => [104, 116, 66, Math.round(127 + 120 * wave(u * 3) * wave(v * 3))]));

/* Four frames in a 2x2 atlas: a flame of growing height. */
const FLAME = addTexture(paint(64, (u, v) => {
  const frame = Math.floor(v * 2) * 2 + Math.floor(u * 2);
  const x = (u * 2) % 1 - 0.5;
  const y = 1 - ((v * 2) % 1);
  const lit = Math.abs(x) < 0.3 * (1 - y) && y < 0.4 + frame * 0.17;
  return [255, 150 + frame * 25, 40, lit ? 255 : 0];
}));
const STENCIL = addTexture(paint(32, (u, v) => Math.abs(radius(u, v) - 0.5) < 0.15 ? [60, 60, 70, 255] : [255, 255, 255, 255]));
const STRIPES = addTexture(paint(32, (u) => Math.floor(u * 4) % 2 === 0 ? [70, 150, 190, 255] : [200, 225, 235, 255]));
/* Leaves, and the darker, yellower colour the light behind them comes through in. */
const LEAVES = addTexture(paint(32, (u, v) => [70 + Math.round(40 * wave(u * 3)), 120 + Math.round(30 * wave(v * 2)), 50, radius(u, v) < 0.95 ? 255 : 0]));
const LEAVES_THROUGH = addTexture(paint(32, (u) => [120 + Math.round(40 * wave(u * 3)), 140, 30, 255]));

/* Baked light: warm towards +u, and shadowed in patches; the floor maps u = x and v = -y. */
const IRRADIANCE = addTexture(blocks('bc6h', 64, (u, v) => bc6hBlock([0.18 + 0.35 * u, 0.22 + 0.2 * u, 0.36 - 0.1 * v])));
/* The sun's shadows in the first channel, the stationary barn light's in the second: a bar across its pool. */
const LIGHT_SHADOWS = addTexture(blocks('bc5', 128, (u, v) => {
  const sun = Math.hypot(u - 0.53, v - 0.48) < 0.07 || (Math.abs(u - 0.5) < 0.14 && Math.abs(v - 0.41) < 0.03);
  const barn = Math.abs(u - 0.28) < 0.006 && Math.abs(v - 0.451) < 0.04;
  return Uint8Array.from([...bc4Block(sun ? 255 : 0), ...bc4Block(barn ? 255 : 0)]);
}));

/* An exit sign: dark housing, pale lettering; the mask lights the lettering green and the rim faintly. */
const letters = (u: number, v: number) => Math.abs(v - 0.5) < 0.18 && Math.abs(u - 0.5) < 0.38 && Math.floor(u * 12) % 3 !== 2;
const SIGN = addTexture(paint(64, (u, v) => letters(u, v) ? [200, 230, 205, 255] : edge(u, v, 0.08) ? [70, 70, 74, 255] : [36, 40, 38, 255]));
const SIGN_GLOW = addTexture(paint(64, (u, v) => letters(u, v) ? [60, 255, 110, 255] : edge(u, v, 0.08) ? [24, 24, 24, 255] : [0, 0, 0, 255]));
/* What a material that emits all over names: a white 4x4. */
const WHITE_GLOW = addTexture(paint(4, () => [255, 255, 255, 255]));
/* The panel's interior in blocks, as compiled tint masks pass through. */
const PANEL_MASK_BLOCKS = addTexture(blocks('bc4', 64, (u, v) => bc4Block(edge(u, v, 0.14) ? 0 : 255)));
/* Layer tints of a 2-way blend: red tints layer 1 on the left half, green layer 2 on the top half. */
const LAYER_TINTS = addTexture(blocks('bc5', 32, (u, v) => Uint8Array.of(...bc4Block(u < 0.5 ? 255 : 0), ...bc4Block(v < 0.5 ? 255 : 0))));
const LAYER_TINTS_TEXELS = addTexture(maskOf(paint(32, (u, v) => [u < 0.5 ? 255 : 0, v < 0.5 ? 255 : 0, 0, 255]), 2));

/* ── materials ────────────────────────────────────────────────────────── */

const IDENTITY: MapAffine = [1, 0, 0, 0, 1, 0];

const material = (texture: number | null, alpha: MapAlphaMode = 'opaque', extra: object = {}) => ({
  texture,
  tintMask: null,
  alpha,
  alphaCutoff: alpha === 'cutout' ? 0.5 : 0,
  fog: 'tint',
  opacity: 1,
  twoSided: false,
  keepBackNormals: false,
  transmissive: null as object | null,
  uv: IDENTITY,
  projected: false,
  unlit: false,
  scroll: [0, 0],
  animation: null,
  tintMaskLayers: false,
  selfIllum: null,
  colorAdjust: null,
  colorAdjustClamped: false,
  colorBoost: 1,
  depthWrite: alpha === 'opaque' || alpha === 'cutout',
  depthTest: true,
  blend: null,
  water: null,
  ...extra,
});

const SAME_COLOUR = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0];
const layer = (texture: number, uvSet: 0 | 1 | 2, vertexColorMode: 0 | 1 | 2 = 0) => ({
  texture,
  height: HEIGHTS,
  uvSet,
  uv: IDENTITY,
  correct: null,
  tinted: SAME_COLOUR,
  tintMask: [1, 1],
  modelTint: true,
  vertexColorMode,
  heightScale: 1,
  heightZero: 0.5,
  softness: 0.1,
  maskWithHeight: 0,
  underlying: 1,
  colorOverlay: 0,
  colorReplace: 1,
  normalReplace: 1,
  heightLodBias: 0,
  facing: null,
  effects: null,
});

/** A border band of the tint on both sides of the seam, and a bevel of `strength` Source units. */
const seam = (mode: MapBorderMode, tint: readonly [number, number, number], strength: number, tintMask = false) => ({
  border: { spread: 0.2, softness: 0.1, offset: 0, tint, layerAmount: [1, 0.5], tintMask, mode },
  bevel: { spread: 0.15, softness: 0.1, offset: 0, strength, curve: 0.3, layerAmount: [1, 1] },
});
/* VRF's texture tint inside the tint mask: warmer. */
const WARMER = [1.2, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0.75, 0];
const single = (texture: number, height: number, uvSet: 0 | 1, uv: MapAffine, tinted: readonly number[]) => ({
  kind: 'height', newBlending: false, colorTint: [1, 0.92, 0.85], modelTintAmount: 1, softnessAtRange: 1,
  layers: [{ ...layer(texture, uvSet), height, uv, tinted, tintMask: [2, 1] }],
  overlay: null,
});

const MATERIALS: ReturnType<typeof material>[] = [];
/** Lists a material and returns its index. */
const addMaterial = (entry: ReturnType<typeof material>): number => MATERIALS.push(entry) - 1;

const FLOOR = addMaterial(material(GROUND));
const BRICK = addMaterial(material(BRICKS));
const WOOD = addMaterial(material(CRATE));
const TINTED_PANEL = addMaterial(material(PANEL, 'opaque', { tintMask: PANEL_MASK }));
const UNTEXTURED = addMaterial(material(null));
/* Its back faces, turned to the viewer, take the probes' light off its back. */
const WIRE = addMaterial(material(FENCE, 'cutout', { twoSided: true }));
/* Its back faces are shaded with the front's normal, as some CS2 foliage is. */
const GRILLE = addMaterial(material(FENCE, 'cutout', { twoSided: true, keepBackNormals: true, projected: true, uv: [0.5, 0, 0, 0, 0.5, 0] }));

// Each blend mode with the fog its shader takes: a translucent unlit sheet fades (as an unlit multiply does), an
// overlay's multiply is tinted, an overlay's mod2x fades to grey, an unlit mod2x is mixed to grey before it is tinted
// and a modulating decal is tinted, an additive sheet fades, lit as a complex one with a glow in its albedo, and glass
// dims the light through it. Overlays with and without F_LIT, the lit ones shading their factor.
const MARKER = addMaterial(material(SITE_MARKER, 'blend', { opacity: 0.9, fog: 'fade' }));
const DIRT = addMaterial(material(SMUDGE, 'multiply', { unlit: true }));
const LIT_DIRT = addMaterial(material(SMUDGE, 'multiply'));
const SHADE = addMaterial(material(SMUDGE, 'multiply', { fog: 'fade', unlit: true }));
const WORN = addMaterial(material(WEAR, 'mod2x', { fog: 'mod2x', unlit: true }));
const LIT_WORN = addMaterial(material(WEAR, 'mod2x', { fog: 'mod2x' }));
const SCUFF = addMaterial(material(WEAR, 'mod2x', { unlit: true }));
const STAIN = addMaterial(material(WEAR, 'mod2x', { fog: 'premixed', unlit: true }));
const LAMP = addMaterial(material(GLOW, 'additive', { fog: 'fade', unlit: true }));
const CANDLE = addMaterial(material(GLOW, 'additive', {
  fog: 'fade', selfIllum: { mask: WHITE_GLOW, scale: [0.8, 0.6, 0.4], albedoFactor: 1, scroll: [0, 0] },
}));
const PANE = addMaterial(material(STRIPES, 'blend', { opacity: 0.35, fog: 'glass' }));

const HEIGHT_BLEND = addMaterial(material(GROUND, 'opaque', { blend: {
  kind: 'height', newBlending: false, colorTint: [1, 1, 1], modelTintAmount: 1, softnessAtRange: 1,
  layers: [layer(GROUND, 1, 1), layer(MOSS, 1), layer(BRICKS, 0)],
  overlay: { texture: VARIATION, uvSet: 2, uv: IDENTITY, layerStrength: [1, 1, 1], maskStrength: [0, 0, 0], darkness: 0.5, brightness: 0.5 },
} }));
const MASK = {
  kind: 'mask', layer2: MOSS, layer1Uv: IDENTITY, layer2Uv: [1.5, 0, 0, 0, 1.5, 0], tint1: [1, 1, 1], tint2: [1, 1, 1],
  mask: { texture: BLEND_NOISE, channel: 'r', uv: IDENTITY, softness: { source: 'constant', value: 0.2 },
    border: { offset: 0.1, softness: 0.2, strength: 0.6, tint: [0.3, 0.4, 0.2] } },
};
const MASK_BLEND = addMaterial(material(BRICKS, 'opaque', { blend: MASK }));
/* csgo_simple_2way_blend with F_ENABLE_TINT_MASKS: each layer tinted by its own channel, in blocks and in texels. */
const LAYER_TINTED = addMaterial(material(BRICKS, 'opaque', { blend: MASK, tintMask: LAYER_TINTS, tintMaskLayers: true }));
const LAYER_TINTED_TEXELS = addMaterial(material(BRICKS, 'opaque', { blend: MASK, tintMask: LAYER_TINTS_TEXELS, tintMaskLayers: true }));
const DECAL = addMaterial(material(CRATE, 'opaque', { blend: { kind: 'decal', texture: STENCIL, multiply: true } }));
/* csgo_environment: one height layer, its vertex colour and instance tint inside the tint mask. */
const STONES = addMaterial(material(GROUND, 'opaque', { blend: single(GROUND, STONE_HEIGHTS, 1, IDENTITY, WARMER) }));
/* Tinted everywhere, and projected. */
const PROJECTED_GROUND = addMaterial(material(GROUND, 'opaque', { blend: single(GROUND, HEIGHTS, 0, [2, 0, 0, 0, 2, 0], SAME_COLOUR) }));
/* Cut out on a scaled layer, whose transform the coverage footprint follows. */
const CUTOUT_LAYER = addMaterial(material(FENCE, 'cutout', { blend: single(FENCE, HEIGHTS, 1, [2, 0, 0, 0, 2, 0], SAME_COLOUR) }));
/* Seam borders and bevels on the old path (multiply, mod2x) and the new one (colorize, replace), of two and three layers. */
const OLD_SEAMS = addMaterial(material(GROUND, 'opaque', { blend: {
  kind: 'height', newBlending: false, colorTint: [1, 1, 1], modelTintAmount: 1, softnessAtRange: 1,
  layers: [layer(GROUND, 1), { ...layer(MOSS, 1), effects: seam('multiply', [0.35, 0.28, 0.2], 6) },
    { ...layer(BRICKS, 1), heightLodBias: 1, effects: seam('mod2x', [0.7, 0.6, 0.5], -4) }],
  overlay: null,
} }));
const NEW_SEAMS = addMaterial(material(GROUND, 'opaque', { blend: {
  kind: 'height', newBlending: true, colorTint: [1, 1, 1], modelTintAmount: 1, softnessAtRange: 2,
  layers: [layer(GROUND, 1), { ...layer(MOSS, 1, 2), height: STONE_HEIGHTS, effects: seam('colorize', [0.9, 0.4, 0.2], 6, true) },
    { ...layer(BRICKS, 1), normalReplace: 0.5, effects: seam('replace', [0.2, 0.2, 0.25], 4) }],
  overlay: null,
} }));
/* Projected, under a projected colour overlay, on both paths. */
const OLD_SEAMS2 = addMaterial(material(GROUND, 'opaque', { blend: {
  kind: 'height', newBlending: false, colorTint: [1, 1, 1], modelTintAmount: 1, softnessAtRange: 1,
  layers: [layer(GROUND, 1), { ...layer(MOSS, 0), effects: seam('multiply', [0.35, 0.28, 0.2], 6) }],
  overlay: { texture: VARIATION, uvSet: 0, uv: IDENTITY, layerStrength: [1, 1, 0], maskStrength: [0, 0, 0], darkness: 0.5, brightness: 0.5 },
} }));
const NEW_SEAMS2 = addMaterial(material(GROUND, 'opaque', { blend: {
  kind: 'height', newBlending: true, colorTint: [1, 1, 1], modelTintAmount: 1, softnessAtRange: 2,
  layers: [layer(GROUND, 1), { ...layer(MOSS, 0, 2), height: STONE_HEIGHTS, effects: seam('colorize', [0.9, 0.4, 0.2], 6, true) }],
  overlay: { texture: VARIATION, uvSet: 0, uv: IDENTITY, layerStrength: [1, 1, 0], maskStrength: [0, 0, 0], darkness: 0.5, brightness: 0.5 },
} }));
/* A quarter of a turn less a little, about the texture's corner. */
const TURNED = addMaterial(material(STRIPES, 'opaque', { uv: [0.5, -0.866, 0, 0.866, 0.5, 0] }));
const PROJECTED = addMaterial(material(BRICKS, 'opaque', { projected: true, uv: [1.5, 0, 0, 0, 1.5, 0] }));

const WATER = {
  waves: WAVES, debris: DEBRIS, depth: 40, maxDepth: 1, fogColor: [0.48, 0.45, 0.23], fogStrength: 4, decayColor: [0.44, 0.88, 0.96],
  decayStrength: 2, fogShadowStrength: 0.5, darkening: 0.8, waveScale: [24, 16], direction: 1.5, speed: 0.8, iterations: 3,
  frequencyWeights: [0.15, 0.3, 0.2], phaseOffset: 0.4, sharpness: 0.6, normalStrength: 1, roughness: [0.2, 0.8],
  debrisRange: [0, 0.8], debrisScale: 200, debrisSharpness: 10, debrisReflectance: 0.1, debrisTint: [1, 1, 1],
  reflectance: 0.1, fresnelExponent: 5, specularPower: 300, specularNormalMultiple: 2, bloomBoostStrength: 100,
  bloomBoostThreshold: 0.7, reflectionType: 1, simpleSkyReflection: [0.2, 0.3, 0.45],
  environmentBrightness: 1, glossiness: 0.75, reflectionDistance: 0.5, capture: null,
};
/* The environment map baked around the pools, its box turned a quarter about Z; it is cube 1. */
const CAPTURE = {
  cube: 1, origin: [1150, -1050, 0], rotation: [[0, 1, 0], [-1, 0, 0], [0, 0, 1]], mins: [-500, -600, -64], maxs: [500, 600, 640],
  normalization: [0, 0, 0.05, 0.3],
};
const POOL = addMaterial(material(null, 'blend', { water: { ...WATER, capture: CAPTURE } }));
const FLAT_POOL = addMaterial(material(null, 'blend', { water: { ...WATER, debris: null, reflectionType: 0 } }));
/* Screen space reflections are not drawn: it reflects its environment map alone. */
const GLASSY_POOL = addMaterial(material(null, 'blend', { water: { ...WATER, reflectionType: 2, glossiness: 0.95, capture: CAPTURE } }));
/* No environment map covers it: it reflects nothing. */
const DARK_POOL = addMaterial(material(null, 'blend', { water: { ...WATER, debris: null } }));
/* In the 3D skybox, where it reflects the sky cube. */
const SKY_POOL = addMaterial(material(null, 'blend', { water: { ...WATER, debris: null } }));

const FIRE = addMaterial(material(FLAME, 'additive', { twoSided: true, unlit: true, animation: { grid: [2, 2], frames: 4, frameSeconds: 0.1, offsetSeconds: 0 } }));
const SCROLLING = addMaterial(material(STRIPES, 'opaque', { scroll: [0.25, 0] }));
// Foliage cards, lit through from behind: in their albedo, and in a colour of their own, more saturated and a little
// darker (csgo_foliage with g_bApplyColorCorrectionToTransmissiveColor). The second's albedo is saturated too, and
// stops at zero as foliage's does.
const SATURATED = [1.2, -0.1, -0.1, 0, -0.1, 1.2, -0.1, 0, -0.1, -0.1, 1.2, 0];
const FOLIAGE = addMaterial(material(STRIPES, 'cutout', { twoSided: true, transmissive: { texture: null, colorAdjust: null } }));
const LEAF_CARD = addMaterial(material(LEAVES, 'cutout', {
  twoSided: true, transmissive: { texture: LEAVES_THROUGH, colorAdjust: [1.1, -0.1, -0.1, 0, -0.05, 1, -0.05, 0, -0.1, -0.1, 1.1, 0] },
  colorAdjust: SATURATED, colorAdjustClamped: true,
}));

/* A lit static overlay's colour matrix after the tint: a little darker and cooler. */
const COOLER = [0.85, 0, 0, 0, 0, 0.9, 0, 0, 0, 0, 1, 0.02];
/* Lettering that glows in the dark, the albedo left out of its light; colour adjusted as a lit overlay is. */
const EXIT_SIGN = addMaterial(material(SIGN, 'opaque', {
  selfIllum: { mask: SIGN_GLOW, scale: [6, 6, 6], albedoFactor: 0, scroll: [0, 0] }, colorAdjust: COOLER,
}));
/* Emitting all over, coloured by its tinted albedo, through a white mask that scrolls. */
const LIGHT_PANEL = addMaterial(material(PANEL, 'opaque', {
  tintMask: PANEL_MASK_BLOCKS, selfIllum: { mask: WHITE_GLOW, scale: [1.5, 1.2, 0.8], albedoFactor: 1, scroll: [0.5, 0] },
}));
/* csgo_effects with a colour boost, drawn over everything (F_DISABLE_Z_BUFFERING). */
const BOOSTED = addMaterial(material(GLOW, 'additive', { twoSided: true, unlit: true, colorBoost: 4, depthTest: false, fog: 'fade' }));
/* An unlit static overlay: desaturated and warmed before its tint. */
const UNLIT_OVERLAY = addMaterial(material(STRIPES, 'opaque', {
  unlit: true, colorAdjust: [0.5, 0.4, 0.1, 0.05, 0.3, 0.6, 0.1, 0, 0.3, 0.4, 0.3, -0.05],
}));
/* A translucent csgo_complex pane, which writes depth. */
const DEPTH_PANE = addMaterial(material(PANEL, 'blend', { opacity: 0.55, depthWrite: true }));

/* ── lighting ─────────────────────────────────────────────────────────── */

const LIGHTING = {
  sunDirection: [-0.372, 0.335, 0.866].map((value, _, all) => value / Math.hypot(...all)),
  sunColor: [3, 2.21, 1.35],
  lightmap: { irradiance: IRRADIANCE, shadow: LIGHT_SHADOWS, sunChannel: 0, uvScale: [LIGHTMAP_SCALE, LIGHTMAP_SCALE] },
  lights: [] as object[],
};

/* ── post processing ──────────────────────────────────────────────────── */

const POST = {
  // Nearly linear, as on several shipped maps.
  tonemap: { scale: 2.24, shoulder: 0, linearStrength: 0.001, linearAngle: 0.001, toeStrength: 1, toeNum: 1, toeDen: 1, white: 2 ** 1.5 },
  // Eye adaptation whose range holds the metered target of every view, compensated back to about one.
  exposure: { min: 0.2, max: 0.6, compensation: 2.5 },
  // All three blends at once, as CS2 composites them; low enough that the sunlit floor blooms.
  bloom: {
    strengths: [0.2, 0.15, 0.05], threshold: 0.2, thresholdWidth: 0.6,
    blurTints: [[0.15, 0.15, 0.15], [0.15, 0.15, 0.15], [0.15, 0.15, 0.15], [0.15, 0.15, 0.15], [0.4, 0.36, 0.3]],
  },
  // An elliptical, warm darkening of the corners; shipped volumes leave theirs off.
  vignette: { center: [0, 0], radius: 0.6, feather: 0.8, exponent: 2, scale: 0.7, tint: [1, 0.9, 0.8] },
};
const LUT_SIZE = 16;

/** A warm grade with a gentle S-curve, of the encoded colour: red fastest, then green, then blue. */
function gradeTable(): Uint8Array {
  const texels = new Uint8Array(LUT_SIZE ** 3 * 4);
  const curve = (x: number) => x + 0.25 * (x * x * (3 - 2 * x) - x);
  const warm = [1.04, 1, 0.92];
  for (let index = 0; index < LUT_SIZE ** 3; index += 1) {
    const rgb = [index % LUT_SIZE, Math.floor(index / LUT_SIZE) % LUT_SIZE, Math.floor(index / LUT_SIZE ** 2)];
    rgb.forEach((step, channel) => { texels[index * 4 + channel] = Math.round(Math.min(1, curve(step / (LUT_SIZE - 1)) * warm[channel]!) * 255); });
    texels[index * 4 + 3] = 255;
  }
  return texels;
}

/* The lights shaded at run time, as map_render/lighting/lights.rs builds them (docs/map-scene/lighting.md). */
type Row = readonly [number, number, number, number];
const dot3 = (a: Point, b: Point) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
/** A row of the light's view: the distance along `axis` from `eye`, scaled. */
const view = (axis: Point, eye: Point, scale = 1, offset = 0): Row =>
  [axis[0] * scale, axis[1] * scale, axis[2] * scale, (offset - dot3(axis, eye)) * scale];
function reach(corners: readonly Point[]): [Point, Point] {
  const along = (pick: (...values: number[]) => number) => [0, 1, 2].map((axis) => pick(...corners.map((corner) => corner[axis]!))) as unknown as Point;
  return [along(Math.min), along(Math.max)];
}
function corners(eye: Point, [forward, side, up]: readonly [Point, Point, Point], depths: readonly number[], extent: (depth: number) => [number, number]): Point[] {
  return depths.flatMap((depth) => {
    const [a, b] = extent(depth);
    return [[-1, -1], [-1, 1], [1, -1], [1, 1]].map(([sa, sb]) =>
      [0, 1, 2].map((i) => eye[i]! + forward[i]! * depth + side[i]! * sa! * a + up[i]! * sb! * b) as unknown as Point);
  });
}
const NO_BOX: readonly Row[] = [[0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]];
/** The rows into an axis-aligned precomputed box around `center`, shrunk by 0.999 as lights.rs shrinks it. */
const precomputedBox = (center: Point, extents: Point): Row[] => ([[1, 0, 0], [0, 1, 0], [0, 0, 1]] as const).map((axis, i) =>
  view(axis, center, 0.999 / extents[i]!));

/** A light_barn straight down from `origin`, `half` wide at the luminaire a unit behind it (size_params.z = 1). */
function downBarn(origin: Point, half: number, range: number, color: Point, channel: number | null, roundness: number) {
  const axes = [[0, 0, -1], [0, 1, 0], [1, 0, 0]] as const;
  const [near, far] = [1, 1 + range];
  const eye: Point = [origin[0], origin[1], origin[2] + near];
  const [x, y, z] = [axes[1], axes[2], axes[0]].map((axis) => view(axis, eye));
  return {
    frustum: [x!.map((value) => value * near / half), y!.map((value) => value * near / half),
      z!.map((value, i) => value * far / (far - near) + (i === 3 ? near * far / (near - far) : 0)), z],
    bounds: NO_BOX,
    reach: reach(corners(eye, axes, [near, far], (depth) => [half * depth, half * depth])),
    position: [...eye, near * near],
    color: color.map((value) => value * (near + 100) ** 2),
    distanceFade: [1, 0],
    skirt: [(near + 0.05 * range) / (far * 0.05), (near + 0.9 * range) / (near * 0.1)],
    angleFade: [1, 0],
    forward: axes[0],
    segment: [0, 0, 0],
    edge: [0.75, 0.75, roundness],
    channel,
  };
}

/**
 * A light whose frustum is a box `depth` deep along `forward` and `half` wide either side: an orthographic barn
 * (`omni` false: directional, unfading), or the single box of an omni2 or rect light, which shines from `origin`.
 */
function boxLight(origin: Point, axes: readonly [Point, Point, Point], [back, range]: readonly [number, number], half: [number, number], omni: {
  readonly angleFade: readonly [number, number]; readonly segment: number;
} | null, color: Point, channel: number | null) {
  const [forward, side, up] = axes;
  return {
    frustum: [view(side, origin, 1 / half[0]), view(up, origin, 1 / half[1]), view(forward, origin, 1 / (back + range), back), [0, 0, 0, 1]],
    bounds: NO_BOX,
    reach: reach(corners(origin, axes, [-back, range], () => half)),
    position: omni === null ? [...forward.map((value) => -value), 0] : [...origin, 1],
    color,
    distanceFade: omni === null ? [1, 0] : [10, -10 / range],
    skirt: omni === null ? [10, 10] : [0, 0],
    angleFade: omni?.angleFade ?? [1, 0],
    forward,
    segment: side.map((value) => value * (omni?.segment ?? 0)),
    edge: omni === null ? [0.75, 0.75, 0] : [1, 1, 0],
    channel,
  };
}

LIGHTING.lights.push(
  // Stationary, its baked shadows in the lightmap's second channel, over the lightmapped floor.
  downBarn([-900, 200, 400], 0.4, 500, [6, 5, 3.5], 1, 0.5),
  // Dynamic and orthographic, on the brick wall's face towards -Y.
  boxLight([0, -200, 96], [[0, 1, 0], [-1, 0, 0], [0, 0, 1]], [0, 600], [180, 60], null, [1.5, 0.6, 0.3], null),
  // A dynamic omni2 with a luminaire segment, by the tinted panel.
  boxLight([700, -600, 60], [[1, 0, 0], [0, 1, 0], [0, 0, 1]], [300, 300], [300, 300], { angleFade: [1, 0], segment: 24 },
    [60_000, 70_000, 90_000], null),
  // A stationary omni2 above the crate, its baked shadows in the vertex shadows of the third channel; its precomputed
  // box cuts its pool off square on the floor.
  { ...boxLight([-64, 0, 200], [[1, 0, 0], [0, 1, 0], [0, 0, 1]], [300, 300], [300, 300], { angleFade: [1, 0], segment: 0 },
    [50_000, 40_000, 30_000], 2), bounds: precomputedBox([-64, 0, 100], [200, 200, 150]) },
  // A rect light behind the foliage cards, lighting the hemisphere toward -Y: only transmission shows it in front.
  boxLight([1750, -250, 100], [[0, -1, 0], [1, 0, 0], [0, 0, 1]], [0, 250], [250, 250], { angleFade: [0, -1], segment: 0 },
    [40_000, 60_000, 30_000], null),
  // A dynamic omni2 low over the environment-mapped pool, which glints with it.
  boxLight([900, -900, 60], [[1, 0, 0], [0, 1, 0], [0, 0, 1]], [200, 200], [200, 200], { angleFade: [1, 0], segment: 0 },
    [8_000, 7_200, 4_800], null),
);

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

/** A wall facing -X, standing on the floor from `y1` on its left to `y0` on its right. */
const pane = (x: number, y0: number, y1: number, height: number, z = 0): Face =>
  [[x, y1, z], [x, y0, z], [x, y0, z + height], [x, y1, z + height]];

/** The sides of a standing prism of `sides` faces around a vertical axis at `x`, `y`. */
function pillar(x: number, y: number, radius: number, height: number, sides: number): Face[] {
  const at = (side: number, z: number): Point => {
    const angle = (side / sides) * 2 * Math.PI;
    return [x + radius * Math.cos(angle), y + radius * Math.sin(angle), z];
  };
  return Array.from({ length: sides }, (_, side) => [at(side, 0), at(side + 1, 0), at(side + 1, height), at(side, height)] as const);
}

/** A unit Source-space normal folded onto the octahedron, as map_scene/geometry.rs `octahedral` writes it. */
function octahedral([x, y, z]: Point): [number, number] {
  const sign = (value: number) => (value >= 0 ? 1 : -1);
  const length = Math.abs(x) + Math.abs(y) + Math.abs(z);
  const [u, v] = [x / length, y / length];
  const folded = z < 0 ? [(1 - Math.abs(v)) * sign(u), (1 - Math.abs(u)) * sign(v)] : [u, v];
  return folded.map((value) => Math.round(value * 127)) as [number, number];
}

/** A slope rising towards +Y, facing up and -Y. */
const ramp = (x0: number, x1: number, y0: number, y1: number, height: number): Face =>
  [[x0, y0, 0], [x1, y0, 0], [x1, y1, height], [x0, y1, height]];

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
  /** Smoothed around the vertical axis through this point; otherwise each face has its own normal. */
  readonly axis?: readonly [number, number];
  /** The baked shadows of the four light channels at each face's corners. */
  readonly shadows?: Corners;
}

/** Layer 2 rises to the right, layer 3 to the top. */
const SEAM_PAINT: Corners = [[0, 0, 0, 0], [255, 0, 0, 0], [255, 255, 0, 0], [0, 255, 0, 0]];

const BATCHES: readonly BatchSource[] = [
  { material: FLOOR, faces: [floorSquare(0, 0, 2048)], tile: 256, lightmapped: true },
  { material: BRICK, faces: box([-512, 256, 0], [512, 288, 192]), tile: 96 },
  { material: UNTEXTURED, faces: box([-512, 256, 192], [512, 288, 208]), tile: 64, tint: [92, 112, 132, 255] },
  { material: WOOD, faces: box([-192, -128, 0], [64, 128, 96]), tile: null,
    shadows: [[0, 0, 0, 0], [0, 0, 255, 0], [0, 0, 255, 0], [0, 0, 0, 0]] },
  { material: FOLIAGE, faces: [wall(1600, 1750, -400, 160)], tile: 160 },
  { material: LEAF_CARD, faces: [wall(1750, 1900, -400, 160)], tile: 75 },
  { material: BRICK, faces: pillar(-560, -260, 72, 224, 12), tile: 96, axis: [-560, -260] },
  { material: TINTED_PANEL, faces: box([256, -512, 0], [512, -256, 160]), tile: null, tint: [190, 66, 52, 255] },
  { material: WIRE, faces: [wall(-1300, -700, -1000, 112)], tile: 112 },
  { material: GRILLE, faces: [wall(-650, -350, -1000, 112)], tile: null },
  { material: CUTOUT_LAYER, faces: [wall(-340, -140, -1000, 112)], tile: 112 },
  { material: MARKER, faces: [floorSquare(-700, -780, 176)], tile: null, overlay: 1 },
  { material: DIRT, faces: [floorSquare(-200, -760, 200)], tile: null, overlay: 2 },
  { material: WORN, faces: [floorSquare(100, -950, 200)], tile: null, overlay: 3 },
  { material: LAMP, faces: [floorSquare(-1150, -380, 220)], tile: null, overlay: 4 },
  { material: SHADE, faces: [floorSquare(-450, -950, 160)], tile: null, overlay: 5 },
  // Tinted in linear light.
  { material: SCUFF, faces: [floorSquare(500, -900, 160)], tile: null, overlay: 6, tint: [255, 150, 110, 255] },
  { material: STAIN, faces: [floorSquare(150, -500, 100)], tile: null, overlay: 7 },
  { material: LIT_DIRT, faces: [floorSquare(-300, -400, 90)], tile: null, overlay: 8 },
  { material: LIT_WORN, faces: [floorSquare(-300, -150, 70)], tile: null, overlay: 9 },
  { material: CANDLE, faces: [floorSquare(-600, -450, 60)], tile: null, overlay: 10 },
  { material: PANE, faces: [wall(-400, -100, -1300, 160)], tile: null },
  { material: HEIGHT_BLEND, faces: [wall(700, 1100, 600, 192)], tile: 192, second: true, tint: [255, 236, 214, 255],
    weights: [[0, 0, 0, 0], [255, 0, 0, 0], [255, 255, 0, 0], [0, 255, 0, 0]],
    colors: [[255, 255, 255, 255], [255, 255, 255, 255], [180, 140, 110, 255], [255, 255, 255, 255]] },
  { material: MASK_BLEND, faces: [wall(1150, 1550, 600, 192)], tile: 192,
    weights: [[0, 0, 0, 255], [255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 0, 255]] },
  { material: DECAL, faces: box([-1000, 600, 0], [-840, 760, 160]), tile: null, second: true },
  { material: POOL, faces: [floorSquare(900, -900, 220, 8)], tile: null,
    weights: [[40, 0, 0, 0], [200, 0, 0, 0], [200, 0, 255, 0], [40, 0, 255, 0]] },
  ...([[FLAT_POOL, 1400, -750], [GLASSY_POOL, 1400, -1250], [DARK_POOL, 1750, -350]] as const).map(([material, x, y]) =>
    ({ material, faces: [floorSquare(x, y, 140, 8)], tile: null, weights: [[40, 0, 0, 0], [200, 0, 0, 0], [200, 0, 0, 0], [40, 0, 0, 0]] as Corners })),
  { material: FIRE, faces: [wall(-1300, -1200, 500, 128)], tile: null },
  { material: SCROLLING, faces: [wall(-1150, -950, 500, 96)], tile: 96 },
  { material: TURNED, faces: [wall(-700, -400, 1000, 160)], tile: 96 },
  { material: STONES, faces: [wall(-300, 100, 1000, 192)], tile: 192, tint: [200, 120, 90, 255],
    colors: [[255, 255, 255, 255], [120, 160, 220, 255], [120, 160, 220, 255], [255, 255, 255, 255]] },
  // A box and a ramp steep enough that the second plane takes a share.
  { material: PROJECTED, faces: [...box([200, 1100, 0], [400, 1300, 120]), ramp(450, 650, 1100, 1300, 170)], tile: null, lightmapped: true },
  { material: PROJECTED_GROUND, faces: [...box([-1300, 1100, 0], [-1100, 1300, 120]), ramp(-1050, -850, 1100, 1300, 170)], tile: null,
    tint: [120, 200, 120, 255] },
  // Seams on walls, and on raised floors, where the sun shows their bevels; the new path's floor is lightmapped.
  ...([[OLD_SEAMS, 700], [NEW_SEAMS, 1150]] as const).flatMap(([material, x]) => [
    { material, faces: [wall(x, x + 400, 1000, 192)], tile: 192, weights: SEAM_PAINT },
    { material, faces: [floorSquare(x + 200, 1300, 200, 4)], tile: 192, weights: SEAM_PAINT, lightmapped: material === NEW_SEAMS },
  ]),
  // Behind the projected boxes, not in front of them.
  ...([[OLD_SEAMS2, 1600, 1000], [NEW_SEAMS2, 150, 1500]] as const).map(([material, x, y]) =>
    ({ material, faces: [wall(x, x + 400, y, 192)], tile: 192, weights: SEAM_PAINT })),
  // Ahead of the second street view, right to left: a card drawn over everything, a glowing sign, a pane that writes
  // depth over a faded crate, and layer tints in blocks then texels (blue on layer 1's left half, red on layer 2's top
  // half); an unlit overlay on the floor before them, and a panel glowing through a mask in blocks.
  { material: LIGHT_PANEL, faces: box([-900, 120, 0], [-860, 240, 120]), tile: null, tint: [120, 200, 255, 255] },
  { material: BOOSTED, faces: [pane(-640, 140, 260, 120, 20)], tile: null },
  { material: EXIT_SIGN, faces: box([-900, 260, 0], [-860, 380, 120]), tile: null },
  { material: DEPTH_PANE, faces: [pane(-980, 350, 470, 110)], tile: null, tint: [255, 220, 200, 255] },
  { material: WOOD, faces: box([-860, 400, 0], [-780, 480, 80]), tile: null, tint: [255, 255, 255, 110] },
  ...([[LAYER_TINTED, 470], [LAYER_TINTED_TEXELS, 610]] as const).map(([material, y]) =>
    ({ material, faces: [pane(-520, y, y + 130, 192)], tile: null, tint: [90, 140, 230, 255] as const,
      weights: [[0, 0, 0, 255], [255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 0, 255]] as const })),
  { material: UNLIT_OVERLAY, faces: [floorSquare(-1080, 330, 40)], tile: null, overlay: 5, tint: [255, 230, 200, 255] },
];

/** Distant buildings around the sky camera, in sky space. */
const SKY_BATCHES: readonly BatchSource[] = [
  { material: UNTEXTURED, tile: 64, tint: [170, 150, 130, 255],
    faces: [box([200, -60, 0], [240, 20, 70]), box([-260, 40, 0], [-220, 90, 110]), box([-40, 210, 0], [60, 250, 55]), box([30, -270, 0], [80, -230, 90])].flat() },
  { material: SKY_POOL, faces: [floorSquare(-120, -120, 60, 1)], tile: null },
];

/** A batch's manifest entry, its streams appended to the binary section. */
function batch({ append }: VmscWriter, source: BatchSource, origin: Point, step: number) {
  const positions: number[] = [];
  const uvs: number[] = [];
  const indices: number[] = [];
  const lightmapUvs: number[] = [];
  const light: number[] = [];
  const { unlit, transmissive, twoSided, keepBackNormals } = MATERIALS[source.material]!;
  for (const face of source.faces) {
    const first = positions.length / 4;
    const side = (from: Point, to: Point) => Math.hypot(...from.map((value, axis) => to[axis]! - value));
    const u = source.tile === null ? 1 : side(face[0], face[1]) / source.tile;
    const v = source.tile === null ? 1 : side(face[0], face[3]) / source.tile;
    face.forEach((point) => positions.push(...point.map((value, axis) => Math.round((value - origin[axis]!) / step)), 0));
    // Texture origin is the top left, so the bottom corners take the larger v.
    for (const uv of [[0, v], [u, v], [u, 0], [0, 0]]) uvs.push(...uv.map((value) => Math.round(value / UV_STEP)));
    indices.push(first, first + 1, first + 2, first, first + 2, first + 3);
    // Flat faces see more of the sky; those turned from the sun miss it.
    const flat = face.every((point) => point[2] === face[0][2]);
    const [a, b] = [face[1], face[3]].map((corner) => corner.map((value, axis) => value - face[0][axis]!)) as [number[], number[]];
    const normal = [a[1]! * b[2]! - a[2]! * b[1]!, a[2]! * b[0]! - a[0]! * b[2]!, a[0]! * b[1]! - a[1]! * b[0]!];
    const sunlit = normal.reduce((sum, value, axis) => sum + value * LIGHTING.sunDirection[axis]!, 0) > 0;
    face.forEach(([x, y], corner) => {
      lightmapUvs.push(...[(x + 2048) / 4096, (2048 - y) / 4096].map((value) => Math.round(value / LIGHTMAP_SCALE * 65_535)));
      light.push(...(flat ? [80, 86, 104] : [70, 70, 76]), sunlit ? 255 : 0);
      const [dx, dy, dz] = source.axis === undefined ? normal : [x - source.axis[0], y - source.axis[1], 0];
      const length = Math.hypot(dx!, dy!, dz!);
      // A lit vertex's fourth position word holds its normal's two bytes.
      const [low, high] = octahedral([dx! / length, dy! / length, dz! / length]);
      if (!unlit) positions[(first + corner) * 4 + 3] = (low & 0xff) | ((high & 0xff) << 8);
    });
  }
  const vertexCount = positions.length / 4;
  const each = (values: Rgba | Corners): number => append(Uint8Array.from(
    Array.from({ length: vertexCount }, (_, vertex) => typeof values[0] === 'number' ? values as Rgba : (values as Corners)[vertex % 4]!).flat(),
  ));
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
    shadows: source.shadows === undefined ? null : each(source.shadows),
    // The probes' light off the back of a probe-lit surface lit from behind (litFromBehind): a transmissive card's
    // see the dimmer, greener ground behind it, the fence's back a dimmer, bluer street.
    backLight: unlit || source.lightmapped ? null
      : transmissive !== null ? each([52, 64, 44, 0])
        : twoSided && !keepBackNormals ? each([36, 40, 52, 0]) : null,
    indices: append(Uint16Array.from(indices)),
  };
}

/* ── container ────────────────────────────────────────────────────────── */

const cubeBlock = (encoding: 'bc6h' | 'bc1', colour: Rgb): Uint8Array => encoding === 'bc6h' ? bc6hBlock(colour) : bc1Block(colour);

export function mockMapScene(): ArrayBuffer {
  const writer = createVmscWriter();
  const { append, finish } = writer;
  const textures = TEXTURES.map(({ encoding, mips }) => ({
    encoding,
    mips: mips.map(({ width, height, data }) => ({ width, height, offset: append(data), length: data.length })),
  }));

  const batches = BATCHES.map((source) => batch(writer, source, ORIGIN, STEP));
  const sky = {
    reference: [0, 0, 0],
    camera: { origin: [0, 0, 0], scale: 16 },
    sunDirection: LIGHTING.sunDirection,
    sunColor: LIGHTING.sunColor,
    // Its own haze, thicker and bluer than the map's, in map units.
    gradient: { start: 2000, end: 40_000, exponent: 1, heightStart: 0, heightEnd: 0, heightExponent: 0, color: [0.35, 0.45, 0.6], opacity: 0.6 },
    position: { origin: SKY_ORIGIN, step: [SKY_STEP, SKY_STEP, SKY_STEP] },
    batches: SKY_BATCHES.map((source) => batch(writer, source, SKY_ORIGIN, SKY_STEP)),
  };
  // Faces +X -X +Y -Y +Z -Z of a Z-up cube, each of one colour; every level down to one block.
  const cube = (encoding: 'bc6h' | 'bc1', size: number, faces: readonly Rgb[]) => {
    const levels = Array.from({ length: Math.log2(size) - 1 }, (_, level) => size >> level);
    return {
      encoding, sourceSize: size, size,
      mips: levels.map((edge) => {
        const data = Uint8Array.from(faces.flatMap((colour) => Array.from({ length: (edge / 4) ** 2 }, () => [...cubeBlock(encoding, colour)]).flat()));
        return { offset: append(data), length: data.length };
      }),
    };
  };
  const cubes = [
    // The sky: blue overhead, brown underfoot, and each side a little different, so that the orientation can be told.
    cube('bc6h', 16, [[0.5, 0.55, 0.65], [0.3, 0.4, 0.6], [0.6, 0.6, 0.6], [0.4, 0.5, 0.55], [0.15, 0.25, 0.55], [0.12, 0.09, 0.06]]),
    // An environment map of the yard: bright walls, sky above, sand below; shipped below its baked size.
    { ...cube('bc6h', 8, [[1.2, 1, 0.8], [0.9, 0.8, 0.7], [1, 0.9, 0.75], [0.8, 0.75, 0.7], [0.6, 0.8, 1.4], [0.5, 0.42, 0.3]]), sourceSize: 32 },
    // The haze that colours the cubemap fog: an sRGB cube, warm towards +X.
    cube('bc1', 8, [[0.85, 0.75, 0.6], [0.6, 0.65, 0.75], [0.7, 0.7, 0.72], [0.7, 0.7, 0.72], [0.75, 0.8, 0.9], [0.5, 0.45, 0.4]]),
  ];
  const backdrop = { cube: 0, intensity: [1, 1, 1], yaw: 0 };
  const fog = {
    // A haze from the middle of the yard, thickest on the ground and gone above the walls.
    gradient: { start: 300, end: 3000, exponent: 1.2, heightStart: -100, heightEnd: 600, heightExponent: 1.5, color: [0.6, 0.62, 0.68], opacity: 0.6 },
    cubemap: { start: 800, end: 6000, exponent: 1.5, heightStart: -200, heightEnd: 1500, heightExponent: 1, lodBias: 0.6, opacity: 0.7,
      brightness: 1.25, yaw: 30, cube: 2 },
  };

  return finish({ position: { origin: ORIGIN, step: [STEP, STEP, STEP] }, textures, materials: MATERIALS, batches,
    lighting: LIGHTING, post: { ...POST, colorCorrection: { size: LUT_SIZE, offset: append(gradeTable()) } }, sky, cubes, backdrop, fog });
}
