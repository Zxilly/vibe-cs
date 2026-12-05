/**
 * What a map scene needs computed on the CPU, in doubles: everything that
 * depends on time, so that the shaders never see seconds, and the tonemap
 * coefficients, whose differences cancel in single precision. No Three imports.
 */
import type { MapAffine, Pair } from '../../data/vmsc/fields';
import type { MapMaterial } from '../../data/vmsc/materials';
import type { MapTonemap } from '../../data/vmsc/post';
import type { MapWater } from '../../data/vmsc/water';

export type Quad = [number, number, number, number];

const fract = (value: number): number => value - Math.floor(value);

/**
 * The two rows that take a batch's quantised coordinates to its base colour and
 * tint mask coordinates at a time: the coordinate grid, the material's affine,
 * an atlas cell and the scroll, in the order VRF's `GetAnimatedUVs` applies them.
 */
export function baseUvTransform(
  uvOrigin: Pair,
  uvStep: Pair,
  material: Pick<MapMaterial, 'uv' | 'scroll' | 'animation'>,
  /** Texels of the shipped top level. */
  size: Pair,
  seconds: number,
): MapAffine {
  const { uv: [a, b, tx, c, d, ty], scroll, animation } = material;
  const u = [a * uvStep[0], b * uvStep[1], a * uvOrigin[0] + b * uvOrigin[1] + tx] as const;
  const v = [c * uvStep[0], d * uvStep[1], c * uvOrigin[0] + d * uvOrigin[1] + ty] as const;
  // An atlas cell, then the scroll, which is wrapped so that a long replay does not use up the coordinates' precision.
  const place = (row: readonly [number, number, number], span: number, start: number, scrolled: number) =>
    [row[0] * span, row[1] * span, row[2] * span + start + fract(scrolled * seconds)] as const;
  if (animation === null) return [...place(u, 1, 0, scroll[0]), ...place(v, 1, 0, scroll[1])];
  const { grid: [columns, gridRows], frames, frameSeconds, offsetSeconds } = animation;
  const count = Math.floor((offsetSeconds + seconds) / frameSeconds) % frames;
  const frame = count < 0 ? count + frames : count;
  // Half a texel in from the cell's edges, so filtering stays inside it.
  return [
    ...place(u, 1 / columns - 1 / size[0], (frame % columns) / columns + 0.5 / size[0], scroll[0]),
    ...place(v, 1 / gridRows - 1 / size[1], Math.floor(frame / columns) / gridRows + 0.5 / size[1], scroll[1]),
  ];
}

/** How far a texture scrolling `scroll` per second has moved, wrapped to one repeat. */
export const scrollOffset = (scroll: Pair, seconds: number): Pair => [fract(scroll[0] * seconds), fract(scroll[1] * seconds)];

/** Wave texture lookups per octave: [scale u, scale v, low-to-medium weight, share of the high weight]. */
export function waveOctaves(water: MapWater): readonly Quad[] {
  const [low, medium] = water.frequencyWeights;
  return Array.from({ length: 4 }, (_, octave): Quad => {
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
    const travelled = seconds * water.speed * 0.5;
    const offset = [fract(Math.sin(angle) * travelled / Math.sqrt(u)), fract(Math.cos(angle) * travelled / Math.sqrt(v))] as const;
    // Each octave turns, so that the repeats do not line up.
    angle += 3.5 / (octave + 1);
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
