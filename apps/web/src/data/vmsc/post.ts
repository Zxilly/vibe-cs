/** What the map's light goes through on its way to the screen: eye adaptation, the tone curve, bloom, vignette and colour correction. */
import { check, finites, list, object, optional, pair, triple, within, type BufferViews, type Pair, type Triple } from './fields';

export interface MapTonemap {
  /** The exposure bias and the fixed factor of the curve together. */
  readonly scale: number;
  readonly shoulder: number;
  readonly linearStrength: number;
  readonly linearAngle: number;
  readonly toeStrength: number;
  readonly toeNum: number;
  readonly toeDen: number;
  readonly white: number;
}

/** CS2's eye adaptation: middle grey over the scene's mean luminance, kept in the range, times the compensation. */
export interface MapExposure {
  /** Positive, as are the others; the range may be inverted. */
  readonly min: number;
  readonly max: number;
  /** A factor, 2 to the authored stops. */
  readonly compensation: number;
}

export interface MapBloom {
  /** Added to the exposed light, screened over the encoded colour, and blended over the exposed light. */
  readonly strengths: Triple;
  /** The exposure times the luminance of the exposed scene where bloom starts, and over which it fades in. */
  readonly threshold: number;
  /** Positive. */
  readonly thresholdWidth: number;
  /** Tint times weight of the five blur buffers, 1/2 to 1/32 of the screen. */
  readonly blurTints: readonly Triple[];
}

/** A darkening outside a superellipse around a centre of the aperture (VRF ApplyVignette). */
export interface MapVignette {
  /** -1 to 1 across the aperture. */
  readonly center: Pair;
  /** Positive. */
  readonly radius: number;
  /** How far beyond the radius the darkening is complete; positive. */
  readonly feather: number;
  /** Of the norm the distance is measured in; positive. */
  readonly exponent: number;
  /** What remains of the light where the darkening is complete, below one. */
  readonly scale: number;
  readonly tint: Triple;
}

export interface MapPost {
  readonly tonemap: MapTonemap;
  /** Null where the exposure is one. */
  readonly exposure: MapExposure | null;
  readonly bloom: MapBloom | null;
  readonly vignette: MapVignette | null;
  /** A lookup table of the sRGB-encoded colour: RGBA8, `size` a side, red fastest, then green, then blue. */
  readonly colorCorrection: { readonly size: number; readonly texels: Uint8Array } | null;
}

/** The largest table the bake writes; shipped ones are 32 a side. */
const MAX_LUT_SIZE = 64;
/** The bake leaves out bloom whose largest strength is below this; the post pass divides by it. */
const MIN_BLOOM_STRENGTH = 1e-5;

function decodeExposure(value: unknown): MapExposure {
  const exposure = finites(object(value), 'min', 'max', 'compensation');
  check(exposure.min > 0 && exposure.max > 0 && exposure.compensation > 0);
  return exposure;
}

function decodeBloom(value: unknown): MapBloom {
  const source = object(value);
  const { threshold, thresholdWidth } = finites(source, 'threshold', 'thresholdWidth');
  const strengths = triple(source['strengths']);
  const blurTints = list(source['blurTints']).map(triple);
  check(thresholdWidth > 0 && Math.max(...strengths) >= MIN_BLOOM_STRENGTH && blurTints.length === 5);
  return { strengths, threshold, thresholdWidth, blurTints };
}

function decodeVignette(value: unknown): MapVignette {
  const source = object(value);
  const shape = finites(source, 'radius', 'feather', 'exponent', 'scale');
  check(shape.radius > 0 && shape.feather > 0 && shape.exponent > 0 && shape.scale < 1);
  return { center: pair(source['center']), ...shape, tint: triple(source['tint']) };
}

export function decodePost(value: unknown, views: BufferViews): MapPost {
  const source = object(value);
  return {
    tonemap: finites(object(source['tonemap']), 'scale', 'shoulder', 'linearStrength', 'linearAngle', 'toeStrength', 'toeNum', 'toeDen', 'white'),
    exposure: optional(source['exposure'], decodeExposure),
    bloom: optional(source['bloom'], decodeBloom),
    vignette: optional(source['vignette'], decodeVignette),
    colorCorrection: optional(source['colorCorrection'], (entry) => {
      const lut = object(entry);
      const size = within(lut['size'], 2, MAX_LUT_SIZE);
      return { size, texels: views.bytes(lut['offset'], size ** 3 * 4) };
    }),
  };
}
