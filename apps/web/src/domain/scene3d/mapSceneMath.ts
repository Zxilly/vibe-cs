/**
 * What a map scene needs computed on the CPU, in doubles: everything that
 * depends on time, so that the shaders never see seconds, and the tonemap
 * coefficients, whose differences cancel in single precision. No Three imports.
 */
import type { MapMaterial, MapTonemap, MapWater } from '../../data/mapSceneBinary';

export type Pair = readonly [number, number];
export type Quad = [number, number, number, number];

const MAP_MATH_CONFIG = {
  waveOctaveCount: 4,
  waveOctaveTurnRadians: 3.5,
  waveSpeedScale: 0.5,
  atlasHalfTexelInset: 0.5,
} as const;

const fract = (value: number): number => value - Math.floor(value);

/**
 * `uv = quantised * xy + zw` of a batch's base colour and tint mask at a time:
 * the coordinate grid, the material's transform, an atlas cell and the scroll.
 */
export function baseUvTransform(
  uvOrigin: Pair,
  uvStep: Pair,
  material: Pick<MapMaterial, 'uvScale' | 'uvOffset' | 'scroll' | 'animation'>,
  /** Texels of the shipped top level. */
  size: Pair,
  seconds: number,
): Quad {
  const { uvScale, uvOffset, scroll, animation } = material;
  const transform: Quad = [
    uvStep[0] * uvScale[0], uvStep[1] * uvScale[1],
    uvOrigin[0] * uvScale[0] + uvOffset[0], uvOrigin[1] * uvScale[1] + uvOffset[1],
  ];
  if (animation !== null) {
    const { grid: [columns], frames, frameSeconds, offsetSeconds } = animation;
    const count = Math.floor((offsetSeconds + seconds) / frameSeconds) % frames;
    const frame = count < 0 ? count + frames : count;
    const cell = [frame % columns, Math.floor(frame / columns)] as const;
    for (const axis of [0, 1] as const) {
      const cells = animation.grid[axis];
      // Half a texel in from the cell's edges, so filtering stays inside it.
      const span = 1 / cells - 1 / size[axis];
      transform[axis] *= span;
      transform[axis === 0 ? 2 : 3] = transform[axis === 0 ? 2 : 3] * span
        + cell[axis] / animation.grid[axis]
        + MAP_MATH_CONFIG.atlasHalfTexelInset / size[axis];
    }
  }
  // Wrapped, so a long replay does not use up the coordinates' precision.
  transform[2] += fract(scroll[0] * seconds);
  transform[3] += fract(scroll[1] * seconds);
  return transform;
}

/** Wave texture lookups per octave: [scale u, scale v, low-to-medium weight, share of the high weight]. */
export function waveOctaves(water: MapWater): readonly Quad[] {
  const [low, medium] = water.frequencyWeights;
  return Array.from({ length: MAP_MATH_CONFIG.waveOctaveCount }, (_, octave): Quad => {
    const progress = water.iterations > 1 ? octave / (water.iterations - 1) : 0;
    const first = Math.min(1, progress * 2);
    const second = Math.max(0, Math.min(1, progress * 2 - 1));
    const shrink = water.phaseOffset ** octave;
    return [water.waveScale[0] * shrink, water.waveScale[1] * shrink, low + (medium - low) * first, second];
  });
}

/** How far each octave has moved, wrapped to one repeat. */
export function waveOffsets(water: MapWater, seconds: number): readonly Pair[] {
  let angle = water.direction;
  return waveOctaves(water).map(([u, v], octave): Pair => {
    const travelled = seconds * water.speed * MAP_MATH_CONFIG.waveSpeedScale;
    const offset = [fract(Math.sin(angle) * travelled / Math.sqrt(u)), fract(Math.cos(angle) * travelled / Math.sqrt(v))] as const;
    // Each octave turns, so that the repeats do not line up.
    angle += MAP_MATH_CONFIG.waveOctaveTurnRadians / (octave + 1);
    return offset;
  });
}

/**
 * The filmic curve as one fraction, `x (p x + q) / (x (r x + s) + u)`, of the
 * exposed and white-clamped colour, scaled so that white maps to one.
 */
export function tonemapCurve(tonemap: MapTonemap) {
  const { shoulder: a, linearStrength: b, linearAngle: c, toeStrength: d, toeNum: e, toeDen: f, scale, white } = tonemap;
  const p = a * (f - e);
  const q = b * (c * f - e);
  const r = f * a;
  const s = f * b;
  const u = f * f * d;
  const atWhite = white * (p * white + q) / (white * (r * white + s) + u);
  return { p, q, r, s, u, scale, white, gain: 1 / atWhite };
}
