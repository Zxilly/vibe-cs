/** What a batch is drawn with: its textures, alpha, coordinates and animation, and a blend or water. */
import {
  affine, check, colorMatrix, finite, flag, member, object, optional, pair, triple, within, type MapAffine,
  type MapColorMatrix, type Pair, type Triple,
} from './fields';
import { decodeBlend, type MapBlend } from './blends';
import { colour, mask, type TextureRefs } from './textures';
import { decodeWater, type MapWater } from './water';

const ALPHA_MODES = ['opaque', 'cutout', 'blend', 'additive', 'multiply', 'mod2x'] as const;
export type MapAlphaMode = typeof ALPHA_MODES[number];

const FOG_MODES = ['tint', 'fade', 'mod2x', 'premixed', 'glass'] as const;

/**
 * How fog meets the surface, as its CS2 shader picks it: tinted towards the fog's colour, faded out, a mod2x factor
 * faded towards its neutral grey, a mod2x factor mixed towards that grey by alpha before it is tinted, or a glass pane,
 * tinted with the light through it faded.
 */
export type MapFogMode = typeof FOG_MODES[number];

/** The alpha modes each fog mode occurs with. */
const FOG_ALPHA: Readonly<Record<MapFogMode, readonly MapAlphaMode[]>> = {
  tint: ALPHA_MODES,
  fade: ['blend', 'additive', 'multiply'],
  mod2x: ['mod2x'],
  premixed: ['mod2x'],
  glass: ['blend'],
};

export interface MapAnimation {
  /** Columns and rows. */
  readonly grid: Pair;
  readonly frames: number;
  readonly frameSeconds: number;
  readonly offsetSeconds: number;
}

/**
 * The light behind a lit surface that passes through it (F_TRANSMISSIVE_BACKFACE_NDOTL): the light from behind the face
 * times this colour adds to the light in front times the albedo.
 */
export interface MapTransmissive {
  /** sRGB colour on the base colour's coordinates, times the whole vertex tint; null is the tinted, adjusted albedo. */
  readonly texture: number | null;
  /** Rows applied to the texture's colour before the tint; only with a texture. */
  readonly colorAdjust: MapColorMatrix | null;
}

/** Light a lit surface emits: `scale * mask * mix(1, tinted albedo, albedoFactor)`, added before tonemapping. */
export interface MapSelfIllum {
  /** sRGB colour, at the base colour's coordinates. */
  readonly mask: number;
  /** Linear and non-negative. */
  readonly scale: Triple;
  readonly albedoFactor: number;
  /** Mask coordinate units per second, on top of the base scroll. */
  readonly scroll: Pair;
}

export interface MapMaterial {
  /** sRGB base colour; null is white, so the colour comes from the tints. */
  readonly texture: number | null;
  readonly tintMask: number | null;
  /** The tint mask tints the layers of a mask blend apart: red layer 1, green layer 2 (zero in a one-channel mask). */
  readonly tintMaskLayers: boolean;
  readonly alpha: MapAlphaMode;
  readonly alphaCutoff: number;
  readonly fog: MapFogMode;
  readonly opacity: number;
  readonly twoSided: boolean;
  /** The back faces of this two-sided lit material are shaded with the front's normal, not one turned to the viewer. */
  readonly keepBackNormals: boolean;
  /** Only on a lit material without a layer blend, water or projection. */
  readonly transmissive: MapTransmissive | null;
  /** Of the colour texture and tint mask coordinates. */
  readonly uv: MapAffine;
  /** The colour texture is projected along the world axes the surface faces most, scaled by `uv`'s diagonal. */
  readonly projected: boolean;
  /** No lighting applies, and its batches carry no light. */
  readonly unlit: boolean;
  /** Coordinate units per second; zero is still. */
  readonly scroll: Pair;
  readonly animation: MapAnimation | null;
  /** Only on a lit material without a layer blend or water. */
  readonly selfIllum: MapSelfIllum | null;
  /** Rows applied to the base colour: before the tint when unlit, after it when lit. Only without a blend or water. */
  readonly colorAdjust: MapColorMatrix | null;
  /** The adjusted colour stops at zero, as foliage's does; a static overlay's goes below. Only with `colorAdjust`. */
  readonly colorAdjustClamped: boolean;
  /** Multiplier of the final colour. */
  readonly colorBoost: number;
  /** Always set on opaque and cut out materials. */
  readonly depthWrite: boolean;
  readonly depthTest: boolean;
  readonly blend: MapBlend | null;
  readonly water: MapWater | null;
}

function animation(value: unknown): MapAnimation {
  const source = object(value);
  const [columns, rows] = pair(source['grid']);
  check(Number.isSafeInteger(columns) && Number.isSafeInteger(rows) && columns > 0 && rows > 0);
  const frameSeconds = finite(source['frameSeconds']);
  check(frameSeconds > 0);
  return {
    grid: [columns, rows],
    frames: within(source['frames'], 1, columns * rows),
    frameSeconds,
    offsetSeconds: finite(source['offsetSeconds']),
  };
}

function transmissive(value: unknown, refs: TextureRefs): MapTransmissive {
  const source = object(value);
  const decoded = {
    texture: optional(source['texture'], (index) => refs.reference(index, colour)),
    colorAdjust: optional(source['colorAdjust'], colorMatrix),
  };
  check(decoded.colorAdjust === null || decoded.texture !== null);
  return decoded;
}

function selfIllum(value: unknown, refs: TextureRefs): MapSelfIllum {
  const source = object(value);
  const scale = triple(source['scale']);
  check(scale.every((channel) => channel >= 0));
  return {
    mask: refs.reference(source['mask'], colour),
    scale,
    albedoFactor: finite(source['albedoFactor']),
    scroll: pair(source['scroll']),
  };
}

export function decodeMaterial(value: unknown, refs: TextureRefs): MapMaterial {
  const material = object(value);
  const decoded: MapMaterial = {
    texture: optional(material['texture'], (index) => refs.reference(index, colour)),
    tintMask: optional(material['tintMask'], (index) => refs.reference(index, mask)),
    tintMaskLayers: flag(material['tintMaskLayers']),
    alpha: member(ALPHA_MODES, material['alpha']),
    alphaCutoff: finite(material['alphaCutoff']),
    fog: member(FOG_MODES, material['fog']),
    opacity: finite(material['opacity']),
    twoSided: flag(material['twoSided']),
    keepBackNormals: flag(material['keepBackNormals']),
    transmissive: optional(material['transmissive'], (entry) => transmissive(entry, refs)),
    uv: affine(material['uv']),
    projected: flag(material['projected']),
    unlit: flag(material['unlit']),
    scroll: pair(material['scroll']),
    animation: optional(material['animation'], animation),
    selfIllum: optional(material['selfIllum'], (entry) => selfIllum(entry, refs)),
    colorAdjust: optional(material['colorAdjust'], colorMatrix),
    colorAdjustClamped: flag(material['colorAdjustClamped']),
    colorBoost: finite(material['colorBoost']),
    depthWrite: flag(material['depthWrite']),
    depthTest: flag(material['depthTest']),
    blend: optional(material['blend'], (entry) => decodeBlend(entry, refs)),
    water: optional(material['water'], (entry) => decodeWater(entry, refs)),
  };
  // Layer 1 of a height blend is the material's own colour, tinted per layer.
  if (decoded.blend?.kind === 'height') check(decoded.texture === decoded.blend.layers[0].texture && decoded.tintMask === null);
  check(FOG_ALPHA[decoded.fog].includes(decoded.alpha));
  // A premixed sheet draws as one opaque sheet, which takes no opacity.
  check(decoded.fog !== 'premixed' || decoded.opacity === 1);
  check(decoded.water === null || decoded.blend === null);
  check(!decoded.tintMaskLayers || (decoded.tintMask !== null && decoded.blend?.kind === 'mask'));
  const layered = decoded.blend?.kind === 'height' || decoded.blend?.kind === 'mask';
  check(decoded.selfIllum === null || (!decoded.unlit && !layered && decoded.water === null));
  check(decoded.colorAdjust === null || (decoded.blend === null && decoded.water === null));
  check(!decoded.colorAdjustClamped || decoded.colorAdjust !== null);
  const blended = decoded.alpha !== 'opaque' && decoded.alpha !== 'cutout';
  check(decoded.colorBoost >= 0 && (blended || decoded.depthWrite));
  check(!decoded.keepBackNormals || (decoded.twoSided && !decoded.unlit));
  check(!decoded.projected || (decoded.blend === null && decoded.water === null && decoded.animation === null));
  check(decoded.transmissive === null || (!decoded.unlit && !layered && decoded.water === null && !decoded.projected));
  return decoded;
}

/**
 * Its probe-lit batches may carry the probes' light off their back: a lit material without a layer blend, water or
 * projection that is transmissive, or two-sided and reverses the normal of its back faces (map_scene/material.rs
 * `Material::lit_from_behind`).
 */
export function litFromBehind(material: MapMaterial): boolean {
  const layered = material.blend?.kind === 'height' || material.blend?.kind === 'mask';
  return !material.unlit && !layered && material.water === null && !material.projected
    && (material.transmissive !== null || (material.twoSided && !material.keepBackNormals));
}
