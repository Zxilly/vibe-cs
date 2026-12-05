/** Layer blends of a material; mirrors material/blend.rs of source-assets. */
import {
  affine, check, colorMatrix, finite, finites, flag, list, member, object, optional, pair, triple, within,
  type MapAffine, type MapColorMatrix, type Pair, type Triple,
} from './fields';
import { colour, colourOrMask, type TextureRefs } from './textures';

/** 0 biplanar, 1 the first coordinate set, 2 the second. */
export type MapUvSet = 0 | 1 | 2;

export interface MapLayer {
  readonly texture: number;
  readonly height: number;
  readonly uvSet: MapUvSet;
  readonly uv: MapAffine;
  /** Colour correction where the tint mask is zero; null is none. */
  readonly correct: MapColorMatrix | null;
  readonly tinted: MapColorMatrix;
  /** Contrast and brightness of the height texture's tint mask. */
  readonly tintMask: Pair;
  readonly modelTint: boolean;
  readonly vertexColorMode: 0 | 1 | 2;
  readonly heightScale: number;
  readonly heightZero: number;
  /** Mip levels the shipped height texture lies below the game's full one. */
  readonly heightLodBias: number;
  readonly softness: number;
  readonly maskWithHeight: number;
  readonly underlying: number;
  readonly colorOverlay: number;
  readonly colorReplace: number;
  /** How far the layer's flat normal replaces the bevels below it where it lies. */
  readonly normalReplace: number;
  readonly facing: { readonly direction: Triple; readonly spread: number; readonly softness: number } | null;
  /** The seam decoration of layers 2 and 3; null on layer 1. */
  readonly effects: MapSeamEffects | null;
}

const BORDER_MODES = ['multiply', 'replace', 'mod2x', 'colorize'] as const;
export type MapBorderMode = typeof BORDER_MODES[number];

/** A band of colour and a rounded edge where a layer meets the layers below it. */
export interface MapSeamEffects {
  readonly border: {
    readonly spread: number;
    readonly softness: number;
    readonly offset: number;
    /** Linear. */
    readonly tint: Triple;
    /** Lower and upper side. */
    readonly layerAmount: Pair;
    readonly tintMask: boolean;
    readonly mode: MapBorderMode;
  };
  readonly bevel: {
    readonly spread: number;
    readonly softness: number;
    readonly offset: number;
    /** -1 .. 1: the ramp height in Source units on the old blending path, how far the normal tilts toward the ramp on the new one. */
    readonly strength: number;
    readonly curve: number;
    readonly layerAmount: Pair;
  };
}

export interface MapColorOverlay {
  readonly texture: number;
  readonly uvSet: MapUvSet;
  readonly uv: MapAffine;
  readonly layerStrength: Triple;
  readonly maskStrength: Triple;
  readonly darkness: number;
  readonly brightness: number;
}

export interface MapBlendMask {
  readonly texture: number;
  readonly channel: 'r' | 'g' | 'a';
  readonly uv: MapAffine;
  readonly softness:
    | { readonly source: 'constant'; readonly value: number }
    | { readonly source: 'maskRed' }
    | { readonly source: 'paintAlpha' };
  readonly border: { readonly offset: number; readonly softness: number; readonly strength: number; readonly tint: Triple } | null;
}

/** Layers over the material's own colour, which is layer 1. Colours are linear. */
export type MapBlend =
  | {
    readonly kind: 'height';
    readonly newBlending: boolean;
    readonly colorTint: Triple;
    readonly modelTintAmount: number;
    /** `g_flBlendSoftnessDistanceModifierStrength`. */
    readonly softnessAtRange: number;
    /** Layer 1 first; one layer alone is `csgo_environment`, coloured but not weighted. */
    readonly layers: readonly [MapLayer] | readonly [MapLayer, MapLayer] | readonly [MapLayer, MapLayer, MapLayer];
    readonly overlay: MapColorOverlay | null;
  }
  | {
    readonly kind: 'mask';
    readonly layer2: number;
    readonly layer1Uv: MapAffine;
    readonly layer2Uv: MapAffine;
    readonly tint1: Triple;
    readonly tint2: Triple;
    /** Null when the paint alone is the weight. */
    readonly mask: MapBlendMask | null;
  }
  /** A texture on the second coordinate set, multiplied or laid over. */
  | { readonly kind: 'decal'; readonly texture: number; readonly multiply: boolean };

const uvSet = (value: unknown) => within(value, 0, 2) as MapUvSet;

function layer(value: unknown, refs: TextureRefs): MapLayer {
  const source = object(value);
  return {
    texture: refs.reference(source['texture'], colour),
    height: refs.reference(source['height'], colour),
    uvSet: uvSet(source['uvSet']),
    uv: affine(source['uv']),
    correct: optional(source['correct'], colorMatrix),
    tinted: colorMatrix(source['tinted']),
    tintMask: pair(source['tintMask']),
    modelTint: flag(source['modelTint']),
    vertexColorMode: within(source['vertexColorMode'], 0, 2) as 0 | 1 | 2,
    ...finites(source, 'heightScale', 'heightZero', 'softness', 'maskWithHeight', 'underlying', 'colorOverlay', 'colorReplace', 'normalReplace'),
    heightLodBias: within(source['heightLodBias'], 0, 255),
    facing: optional(source['facing'], (entry) => {
      const facing = object(entry);
      return { direction: triple(facing['direction']), ...finites(facing, 'spread', 'softness') };
    }),
    effects: optional(source['effects'], seamEffects),
  };
}

function seamEffects(value: unknown): MapSeamEffects {
  const source = object(value);
  const border = object(source['border']);
  const bevel = object(source['bevel']);
  return {
    border: {
      ...finites(border, 'spread', 'softness', 'offset'),
      tint: triple(border['tint']),
      layerAmount: pair(border['layerAmount']),
      tintMask: flag(border['tintMask']),
      mode: member(BORDER_MODES, border['mode']),
    },
    bevel: { ...finites(bevel, 'spread', 'softness', 'offset', 'strength', 'curve'), layerAmount: pair(bevel['layerAmount']) },
  };
}

function blendMask(value: unknown, refs: TextureRefs): MapBlendMask {
  const source = object(value);
  const softness = object(source['softness']);
  const from = member(['constant', 'maskRed', 'paintAlpha'] as const, softness['source']);
  return {
    texture: refs.reference(source['texture'], colourOrMask),
    channel: member(['r', 'g', 'a'] as const, source['channel']),
    uv: affine(source['uv']),
    softness: from === 'constant' ? { source: from, value: finite(softness['value']) } : { source: from },
    border: optional(source['border'], (entry) => {
      const border = object(entry);
      return { ...finites(border, 'offset', 'softness', 'strength'), tint: triple(border['tint']) };
    }),
  };
}

export function decodeBlend(value: unknown, refs: TextureRefs): MapBlend {
  const source = object(value);
  const kind = member(['height', 'mask', 'decal'] as const, source['kind']);
  if (kind === 'decal') return { kind, texture: refs.reference(source['texture'], colour), multiply: flag(source['multiply']) };
  if (kind === 'mask') {
    return {
      kind,
      layer2: refs.reference(source['layer2'], colour),
      layer1Uv: affine(source['layer1Uv']),
      layer2Uv: affine(source['layer2Uv']),
      tint1: triple(source['tint1']),
      tint2: triple(source['tint2']),
      mask: optional(source['mask'], (entry) => blendMask(entry, refs)),
    };
  }
  const [first, second, third, ...rest] = list(source['layers']).map((entry) => layer(entry, refs));
  // Layer 1 has no seam, and one layer alone no overlay.
  check(first !== undefined && first.effects === null && rest.length === 0);
  const overlay = optional(source['overlay'], (entry) => {
    const overlay = object(entry);
    return {
      texture: refs.reference(overlay['texture'], colour),
      uvSet: uvSet(overlay['uvSet']),
      uv: affine(overlay['uv']),
      layerStrength: triple(overlay['layerStrength']),
      maskStrength: triple(overlay['maskStrength']),
      ...finites(overlay, 'darkness', 'brightness'),
    };
  });
  check(second !== undefined || overlay === null);
  return {
    kind,
    newBlending: flag(source['newBlending']),
    colorTint: triple(source['colorTint']),
    modelTintAmount: finite(source['modelTintAmount']),
    softnessAtRange: finite(source['softnessAtRange']),
    layers: second === undefined ? [first] : third === undefined ? [first, second] : [first, second, third],
    overlay,
  };
}
