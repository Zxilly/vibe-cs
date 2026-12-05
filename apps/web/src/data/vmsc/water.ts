/** A water surface's waves, body, reflection and glint. */
import { check, count, finite, finites, list, object, optional, pair, triple, within, type Pair, type Triple } from './fields';
import { colour, type TextureRefs } from './textures';

export interface MapWater {
  readonly waves: number;
  readonly debris: number | null;
  readonly depth: number;
  readonly maxDepth: number;
  readonly fogColor: Triple;
  readonly fogStrength: number;
  readonly decayColor: Triple;
  readonly decayStrength: number;
  readonly fogShadowStrength: number;
  readonly darkening: number;
  readonly waveScale: Pair;
  readonly direction: number;
  readonly speed: number;
  /** 1 to 4. */
  readonly iterations: number;
  readonly frequencyWeights: Triple;
  readonly phaseOffset: number;
  readonly sharpness: number;
  readonly normalStrength: number;
  readonly roughness: Pair;
  readonly debrisRange: Pair;
  readonly debrisScale: number;
  readonly debrisSharpness: number;
  readonly debrisReflectance: number;
  readonly debrisTint: Triple;
  readonly reflectance: number;
  readonly fresnelExponent: number;
  readonly specularPower: number;
  /** How far the glint's normal is pushed past the wave normal, more with distance. */
  readonly specularNormalMultiple: number;
  /** The glint's factor past 1 - threshold is boosted by strength, so its core blooms. */
  readonly bloomBoostStrength: number;
  readonly bloomBoostThreshold: number;
  /** `F_REFLECTION_TYPE`: 0 reflects `simpleSkyReflection`; 1 the environment map, and 2 screen space reflections over it. */
  readonly reflectionType: 0 | 1 | 2;
  /** Linear. */
  readonly simpleSkyReflection: Triple;
  readonly environmentBrightness: number;
  /** The environment map is read at the roughness 1 - glossiness, blurred further with distance by reflectionDistance. */
  readonly glossiness: number;
  readonly reflectionDistance: number;
  /** Absent where the type reflects none or none covers the surface: it then reflects nothing. */
  readonly capture: MapCapture | null;
}

/** An environment map: a cube of the scene and the box its reflections are corrected against. */
export interface MapCapture {
  readonly cube: number;
  readonly origin: Triple;
  /** World to box rotation, one axis a row. */
  readonly rotation: readonly [Triple, Triple, Triple];
  readonly mins: Triple;
  readonly maxs: Triple;
  /** The capture's luminance along a world direction n is dot((n, 1), normalization); zero leaves it as it is. */
  readonly normalization: readonly [number, number, number, number];
}

function decodeCapture(value: unknown): MapCapture {
  const source = object(value);
  const rows = list(source['rotation']);
  check(rows.length === 3);
  const mins = triple(source['mins']);
  const maxs = triple(source['maxs']);
  check(mins.every((low, axis) => low < maxs[axis]!));
  const normalization = list(source['normalization']).map(finite);
  check(normalization.length === 4);
  return {
    cube: count(source['cube']),
    origin: triple(source['origin']),
    rotation: [triple(rows[0]), triple(rows[1]), triple(rows[2])],
    mins,
    maxs,
    normalization: normalization as unknown as MapCapture['normalization'],
  };
}

export function decodeWater(value: unknown, refs: TextureRefs): MapWater {
  const source = object(value);
  const capture = optional(source['capture'], decodeCapture);
  check(capture === null || source['reflectionType'] !== 0);
  return {
    waves: refs.reference(source['waves'], colour),
    debris: optional(source['debris'], (index) => refs.reference(index, colour)),
    ...finites(source, 'depth', 'maxDepth', 'fogStrength', 'decayStrength', 'fogShadowStrength', 'darkening', 'direction', 'speed',
      'phaseOffset', 'sharpness', 'normalStrength', 'debrisScale', 'debrisSharpness', 'debrisReflectance', 'reflectance',
      'fresnelExponent', 'specularPower', 'specularNormalMultiple', 'bloomBoostStrength', 'bloomBoostThreshold',
      'environmentBrightness', 'glossiness', 'reflectionDistance'),
    fogColor: triple(source['fogColor']),
    decayColor: triple(source['decayColor']),
    waveScale: pair(source['waveScale']),
    iterations: within(source['iterations'], 1, 4),
    frequencyWeights: triple(source['frequencyWeights']),
    roughness: pair(source['roughness']),
    debrisRange: pair(source['debrisRange']),
    debrisTint: triple(source['debrisTint']),
    reflectionType: within(source['reflectionType'], 0, 2) as MapWater['reflectionType'],
    simpleSkyReflection: triple(source['simpleSkyReflection']),
    capture,
  };
}
