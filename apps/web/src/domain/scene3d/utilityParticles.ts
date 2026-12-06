import type { ParticleCurve, UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import type { ReceiverWeights } from './groundFireLayout';
import type { Point3 } from './sceneMath';

/** A flame tongue standing on its base, a camera-facing burst, or light lying on the floor. */
export type GlowKind = 'proceduralOutline' | 'outline' | 'incendiaryClimb' | 'center' | 'tongue' | 'incendiaryFill'
  | 'incendiaryFlame' | 'incendiaryGas' | 'ctIgnitionBurst' | 'ctIgnitionSpray' | 'molotovWarm' | 'molotovGas'
  | 'sprite' | 'ground' | 'groundContact' | 'heFlare' | 'heLens' | 'heFireball';

type FireFrame = UtilitySpriteAtlas['sequences'][number]['frames'][number];

export interface Glow {
  readonly fireFrame?: FireFrame;
  readonly heFrames?: { readonly heat: FireFrame; readonly flame?: FireFrame; readonly smoke: FireFrame; readonly exposed: number };
  /** Vertical component of the authored trail axis. */
  readonly trailLift?: number;
  /** End-cap envelope for the Molotov trail's violet lookup. */
  readonly trailViolet?: number;
  readonly receiverWeights?: ReceiverWeights;
  /** The base of a tongue, the centre of anything else. */
  readonly position: Point3;
  readonly width: number;
  readonly height: number;
  readonly kind: GlowKind;
  readonly intensity: number;
  /** Seed for the card, or exposed fraction for the unrotated HE lens. */
  readonly seed: number;
  /** Seconds the shader scrolls its noise by. */
  readonly time: number;
  /** 0 only adds light; towards 1 it also covers what is behind. */
  readonly cover: number;
  /** Linear light. */
  readonly color: Point3;
}

const PARTICLE_MATH_CONFIG = {
  fnv1aOffsetBasis: 2_166_136_261,
  fnv1aPrime: 16_777_619,
  mulberryIncrement: 0x6d2b79f5,
  uint32Range: 2 ** 32,
  srgb: {
    linearThresholdByte: 10.31475,
    byteScale: 255,
    linearSlope: 12.92,
    offset: 0.055,
    scale: 1.055,
    gamma: 2.4,
  },
  goldenAngleRad: 2.399963,
} as const;

/** A number in [0, 1) that differs between two ids and never changes for one. */
export function seedOf(text: string): number {
  let hash: number = PARTICLE_MATH_CONFIG.fnv1aOffsetBasis;
  for (let index = 0; index < text.length; index += 1) {
    hash = Math.imul(hash ^ text.charCodeAt(index), PARTICLE_MATH_CONFIG.fnv1aPrime);
  }
  return (hash >>> 0) / PARTICLE_MATH_CONFIG.uint32Range;
}

/** A flame keeps its look while others appear and die: it is seeded by where it stands. */
export const flameSeed = (flame: Point3) => seedOf(flame.map((value) => Math.round(value)).join(','));

/** Mulberry32 over a seed: the same sequence for the same seed. */
export function generator(seed: number): () => number {
  let state = Math.floor(seed * PARTICLE_MATH_CONFIG.uint32Range) >>> 0;
  return () => {
    state = (state + PARTICLE_MATH_CONFIG.mulberryIncrement) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / PARTICLE_MATH_CONFIG.uint32Range;
  };
}

export const clamp01 = (value: number) => Math.min(1, Math.max(0, value));

export function particleRange([min, max]: readonly [number, number], sample: number) {
  return min + (max - min) * sample;
}

export function particleCurve(curve: ParticleCurve, time: number): number {
  let left = curve[0]!;
  if (time <= left[0]) return left[1];
  for (let index = 1; index < curve.length; index++) {
    const right = curve[index]!;
    if (time <= right[0]) {
      const length = right[0] - left[0];
      const t = (time - left[0]) / length;
      return left[1] + (right[1] - left[1]) * t * t * (3 - 2 * t)
        + length * t * (1 - t) * (left[3] * (1 - t) - right[2] * t);
    }
    left = right;
  }
  return left[1];
}

export function particleGrowth([start, end, bias]: readonly [number, number, number], phase: number) {
  return particleRange([start, end], phase / (1 + (1 / bias - 2) * (1 - phase)));
}

export function particleLinearColor([r, g, b]: Point3): Point3 {
  const { linearThresholdByte, byteScale, linearSlope, offset, scale, gamma } = PARTICLE_MATH_CONFIG.srgb;
  const channel = (value: number) =>
    value <= linearThresholdByte
      ? value / (byteScale * linearSlope)
      : ((value / byteScale + offset) / scale) ** gamma;
  return [channel(r), channel(g), channel(b)];
}

export function smoothstep(from: number, to: number, value: number): number {
  const t = clamp01((value - from) / (to - from));
  return t * t * (3 - 2 * t);
}

export const easeOut = (value: number) => 1 - (1 - clamp01(value)) ** 3;

/** The angle that spreads points over a disc without lining them up. */
export const GOLDEN_ANGLE = PARTICLE_MATH_CONFIG.goldenAngleRad;
export const TAU = Math.PI * 2;

/** Seconds since the record began, and its whole length. */
export function ageOf(record: ReplayProjectileRecord, tick: number, tickRate: number) {
  return { age: Math.max(0, (tick - record.start_tick) / tickRate), life: Math.max(1 / tickRate, (record.end_tick - record.start_tick) / tickRate) };
}
