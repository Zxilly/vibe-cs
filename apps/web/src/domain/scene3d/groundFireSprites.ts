import { MathUtils } from 'three';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { fireCurve, fireFrameAt, type FireCurveKey, type FireSequence } from './fireSheetAnimation';
import { GroundFireLayout } from './groundFireLayout';
import { groundFireOutline } from './groundFireOutline';
import { incendiaryCenterGlows, incendiaryFillGlow, incendiaryFlames, incendiaryTrails } from './incendiaryFlames';
import type { Point3 } from './sceneMath';
import { ageOf, clamp01, easeOut, flameSeed, generator, type Glow, GOLDEN_ANGLE, seedOf, smoothstep, TAU } from './utilityParticles';

const { lerp } = MathUtils;

export interface FireSheets {
  readonly layout: GroundFireLayout;
  readonly main: readonly FireSequence[];
  readonly molotovCenter: readonly FireSequence[];
  readonly molotov: readonly FireSequence[];
  readonly incendiaryOutline: readonly FireSequence[];
  readonly incendiaryCenter: readonly FireSequence[];
  readonly incendiaryFire: readonly FireSequence[];
  readonly incendiaryGas: readonly FireSequence[];
}

export function groundFireSheets(atlas: UtilitySpriteAtlas | null, supportsHdr: boolean): FireSheets | undefined {
  const sequences = atlas?.sequences.filter(({ id }) => id <= 2);
  return atlas !== null && sequences?.length ? {
    layout: new GroundFireLayout(atlas.fireEdge, atlas.fireFiller),
    main: sequences, molotovCenter: atlas.molotovCenter.sequences.filter(({ id }) => id <= 3),
    molotov: atlas.molotovOutline.sequences.filter(({ id }) => id <= 3),
    incendiaryOutline: supportsHdr ? atlas.incendiaryOutline.sequences.filter(({ id }) => id <= 3) : [],
    incendiaryCenter: supportsHdr ? atlas.incendiaryOutline.sequences.filter(({ id }) => id <= 5) : [],
    incendiaryFire: supportsHdr ? atlas.incendiaryOutline.sequences : [],
    incendiaryGas: atlas.incendiaryGas.sequences,
  } : undefined;
}

const FALLBACK_FLAMES = 11;
/** Billboards per burning flame: one tall in the middle, the rest around it. */
const TONGUES = 4;
const FIRE_FLOOR_TOLERANCE = 1;
const FIRE_TONGUE_HEIGHT = 0.5;
const FIRE_TONGUE_WIDTH = 1.12;
const FIRE_TONGUE_INTENSITY = 0.81;
const FIRE_FLOOR_INTENSITY = 0.4125;
const FIRE_GLOW: Point3 = [1, 0.42, 0.12];
const NO_COLOR: Point3 = [0, 0, 0];

/** The 2D view's turn of an event-only fire, so both views place its flames alike. */
function fallbackTurn(id: string): number {
  let sum = 0;
  for (const character of id) sum = (sum * 31 + character.charCodeAt(0)) % 1_000;
  return sum / 1_000 * TAU;
}

/**
 * Where flames burn: the recorded ones, or, for an event-only fire, the 2D
 * view's golden-angle spread within 0.8 of the radius. Entity-backed fires
 * always carry flames (none empty over the three reference demos).
 */
export function flamePositions(record: ReplayProjectileRecord): readonly Point3[] {
  if (record.flames.length > 0) return record.flames;
  const radius = record.radius ?? 150;
  const seed = fallbackTurn(record.id);
  const [x, y, z] = record.position;
  return Array.from({ length: FALLBACK_FLAMES }, (_, index) => {
    const reach = radius * 0.8 * Math.sqrt((index + 0.5) / FALLBACK_FLAMES);
    const angle = index * GOLDEN_ANGLE + seed;
    return [x + reach * Math.cos(angle), y + reach * Math.sin(angle), z];
  });
}

const centroid = (points: readonly Point3[]): Point3 => {
  const sum = points.reduce<[number, number, number]>((total, point) => [total[0] + point[0], total[1] + point[1], Math.min(total[2], point[2])], [0, 0, Infinity]);
  return [sum[0] / points.length, sum[1] / points.length, sum[2]];
};

// Both groundfire_main_fancy effects author these Hermite curves for sheet playback and radius.
const FIRE_ANIMATION: readonly FireCurveKey[] = [[0, 0, 1.239467], [0.99957, 1, 0.582248]];
const FIRE_RADIUS_END: readonly FireCurveKey[] = [
  [6, 1, -0.195962], [6.420981, 0.917504, -0.545001], [7.10021, 0.400384, -0.454399], [8, 0.2, -0.222701],
];

// main_fancy and main_center both author a birth roll of -60 to 90 degrees.
const fireRoll = (sample: number) => MathUtils.degToRad(lerp(-60, 90, sample));

function mainGlows(glows: Glow[], flame: Point3, seed: number, age: number, radiusScale: number, sequences: readonly FireSequence[]): void {
  const random = generator(seed);
  // A networked fire point stands in for the parent emitter. The authored rate is 1/s,
  // fading linearly from seconds five to six. Invert its integral to seek straight to the last emission.
  const phase = random();
  const fadeTime = clamp01(age - 5);
  const emitted = Math.min(age, 5) + fadeTime * (1 - 0.5 * fadeTime);
  const cycle = Math.floor(emitted + phase);
  const birthCount = cycle - phase;
  const born = birthCount < 5 ? birthCount : 6 - Math.sqrt(Math.max(0, 1 - 2 * (birthCount - 5)));
  const particle = generator((seed + cycle * 0.61803398875) % 1);
  const lifespan = 1 + particle() * 0.1;
  const time = (age - born) / lifespan;
  if (time >= 1) return;
  const sequence = sequences[Math.floor(particle() * sequences.length)]!;
  const radius = 20 + 45 * particle();
  const growth = time / ((1 / 0.75 - 2) * (1 - time) + 1);
  const size = 2 * radius * radiusScale * lerp(0.5, 1, growth);
  const jitterX = (particle() - 0.5) * 10;
  const jitterY = (particle() - 0.5) * 10;
  const fade = 1 - smoothstep(0.85, 1, time);
  const alpha = smoothstep(0, 0.1, time) * fade;
  // ColorInterpolate fades the authored sRGB tint to black separately from alpha.
  const tint = particle();
  const channel = (end: number) => {
    const value = lerp(1, end / 255, tint) * fade;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  glows.push({
    position: [flame[0] + jitterX, flame[1] + jitterY, flame[2] + 1.5],
    width: size / 2, height: size, kind: 'tongue', intensity: alpha, seed: fireRoll(particle()), time, cover: 0,
    color: [channel(117), channel(118), channel(112)], fireFrame: fireFrameAt(sequence, fireCurve(FIRE_ANIMATION, time)),
  });
}

// main_center is emitted by a sibling of main_fancy. It keeps burning while
// the primary sheet winds down, with 0.7 emissions per parent per second.
function centerGlows(glows: Glow[], point: Point3, origin: Point3, pointSeed: number, age: number, sequences: readonly FireSequence[], parentRadius: number): void {
  const seed = (pointSeed + 0.382) % 1;
  const phase = generator(seed)();
  const fading = clamp01(age - 6);
  const count = 0.7 * (Math.min(age, 6) + fading * (1 - 0.5 * fading));
  const latest = Math.floor(count + phase);
  for (let cycle = latest; cycle >= Math.max(0, latest - 1); cycle--) {
    const emission = (cycle - phase) / 0.7;
    const born = emission < 6 ? emission : 7 - Math.sqrt(Math.max(0, 1 - 2 * (emission - 6)));
    if (born < 0) continue;
    const random = generator((seed + cycle * 0.61803398875) % 1);
    const distance = Math.hypot(point[0] - origin[0], point[1] - origin[1], point[2] - origin[2]);
    const spread = clamp01((distance - 25) / 225);
    const lifetime = (1 + random()) * lerp(0.75, 1, spread);
    const t = (age - born) / lifetime;
    if (t >= 1) continue;
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    const radius = MathUtils.clamp(parentRadius * lerp(1.1, 0.5, spread) * lerp(0.6, 1.2, t), 10, 55);
    const z = point[2] - 5 + 7 * random();
    const intensity = lerp(0.392, 0.588, random()) * smoothstep(0, 0.125, t) * (1 - smoothstep(0.5, 1, t));
    glows.push({
      position: [point[0], point[1], z], kind: 'center', width: radius, height: radius * 2,
      seed: fireRoll(random()), time: t, intensity, cover: 0, color: [1, 0.86, 0.62], fireFrame: fireFrameAt(sequence, t),
    });
  }
}

/** The outline renderer emits two short trails per second per parent. Sample the
 * overlapping live emissions directly so seeking needs no particle history. */
function outlineGlows(glows: Glow[], outline: ReturnType<typeof groundFireOutline>, age: number, life: number, sequences: readonly FireSequence[] | undefined, molotov: boolean): void {
  const stop = life * 0.9;
  const opacity = molotov ? 0.75 * smoothstep(0, 0.7, life - age) : 1;
  for (const { position, heading, seed } of outline) {
    const latest = Math.floor(Math.min(age, stop) * 2 + seed);
    for (let cycle = latest; cycle >= Math.max(0, latest - 2); cycle--) {
      const born = (cycle - seed) * 0.5;
      if (born < 0) continue;
      const random = generator((seed + cycle * 0.61803398875) % 1);
      const lifetime = 0.5 + random();
      const t = (age - born) / lifetime;
      if (t >= 1) continue;
      const pick = random();
      const sequence = sequences?.[Math.floor(pick * sequences.length)];
      const radius = (20 + 10 * random()) * lerp(0.5, 1, t);
      const angle = heading + (random() - 0.5) * 0.6;
      const alpha = smoothstep(0, 0.075, t) * (1 - smoothstep(0.15, 1, t));
      const warming = molotov ? smoothstep(0.6, 1, t) : 0;
      glows.push({
        position, kind: sequence ? 'outline' : 'proceduralOutline', width: radius * 0.84, height: radius * 2,
        seed: angle, time: t, intensity: alpha * opacity, cover: molotov ? 0.45 : 1,
        color: sequence ? [1, 1 - 0.74 * warming, 1 - warming] : molotov ? [0.27, 0.045, 0.86] : [0.04, 0.78, 0.73],
        ...(sequence ? { fireFrame: fireFrameAt(sequence, t) } : {}),
      });
    }
  }
}

function proceduralTongues(glows: Glow[], flame: Point3, seed: number, age: number, kindle: number): void {
  const random = generator(seed);
  for (let tongue = 0; tongue < TONGUES; tongue += 1) {
    const angle = random() * TAU;
    const reach = tongue === 0 ? 0 : 10 + 16 * random();
    const phase = random();
    const rate = 1.3 + random() * 1.2;
    const flicker = 0.78 + 0.22 * Math.sin(TAU * (age * rate + phase));
    glows.push({
      position: [flame[0] + Math.cos(angle) * reach, flame[1] + Math.sin(angle) * reach, flame[2] + 2],
      width: (tongue === 0 ? 30 : 18 + 8 * random()) * kindle * FIRE_TONGUE_WIDTH,
      height: (tongue === 0 ? 85 : 45 + 30 * random()) * kindle * flicker * FIRE_TONGUE_HEIGHT,
      kind: 'tongue', intensity: (0.8 + 0.2 * flicker) * FIRE_TONGUE_INTENSITY, seed: (seed + tongue * 0.37) % 1,
      time: age + phase * 10, cover: 0.6, color: NO_COLOR,
    });
  }
}

/** Several swaying tongues per flame, and the fire's light on the floor. */
export function fireGlows(record: ReplayProjectileRecord, tick: number, tickRate: number, sheets?: FireSheets): readonly Glow[] {
  const flames = flamePositions(record);
  const { age, life } = ageOf(record, tick, tickRate);
  const kindle = 0.35 + 0.65 * easeOut(age / 0.4);
  const spriteRadius = sheets === undefined ? 0 : kindle * fireCurve(FIRE_RADIUS_END, age);
  const molotovCenter = record.kind === 'molotov' ? sheets?.molotovCenter : undefined;
  const glows: Glow[] = [];
  const layout = (record.kind === 'incendiary' || record.kind === 'molotov') && record.flames.length > 0
    ? sheets?.layout.at(flames) : undefined;
  if (sheets) {
    const anchors = layout?.filler ?? flames.map((position) => ({ position, seed: flameSeed(position), radius: 30 }));
    // Only the Molotov filler spawns main_fancy. The incendiary's warm sheets
    // are siblings under incendiary_fire01 and emit from its origin.
    if (record.kind === 'incendiary') incendiaryFlames(glows, record, age, life, sheets);
    for (const { position, seed, radius } of anchors) {
      if (record.kind === 'incendiary') {
        if (sheets.incendiaryCenter.length) {
          incendiaryCenterGlows(glows, position, seed, age, life, radius, sheets.incendiaryCenter);
          incendiaryFillGlow(glows, position, seed, age, life, radius, sheets.incendiaryOutline);
        }
      } else {
        mainGlows(glows, position, seed, age, spriteRadius, sheets.main);
        if (molotovCenter?.length) centerGlows(glows, position, record.position, seed, age, molotovCenter, radius);
      }
    }
  } else {
    for (const flame of flames) proceduralTongues(glows, flame, flameSeed(flame), age, kindle);
  }
  // Each ground glow is horizontal. The lowest floor can be behind the
  // map when the same inferno also burns on a stair or raised landing.
  const floors: Point3[][] = [];
  for (const flame of [...flames].sort((a, b) => a[2] - b[2])) {
    const floor = floors.at(-1);
    if (floor && flame[2] - floor[0]![2] <= FIRE_FLOOR_TOLERANCE) floor.push(flame);
    else floors.push([flame]);
  }
  const pulse = 0.85 + 0.15 * Math.sin(TAU * age * 1.7);
  for (const floor of floors.length === 1 ? [flames] : floors) {
    const middle = centroid(floor);
    const reach = Math.max(...floor.map((flame) => Math.hypot(flame[0] - middle[0], flame[1] - middle[1])));
    glows.push({ position: [middle[0], middle[1], middle[2] + 1.5], width: (reach + 80) * kindle, height: 0, kind: 'ground',
      intensity: FIRE_FLOOR_INTENSITY * pulse * Math.min(1, 0.4 + floor.length / 10),
      seed: seedOf(floors.length === 1 ? record.id : `${record.id}:${middle[2]}`), time: age, cover: 0, color: FIRE_GLOW });
  }
  // Draw the alpha-blended fringe over the core and its additive pool of light.
  if (record.kind === 'molotov' || record.kind === 'incendiary') {
    const outline = layout?.edge ?? groundFireOutline(flames);
    if (record.kind === 'incendiary' && sheets?.incendiaryOutline.length) {
      incendiaryTrails(glows, outline, age, life, sheets.incendiaryOutline, sheets.layout);
    } else {
      outlineGlows(glows, outline, age, life, record.kind === 'molotov' ? sheets?.molotov : undefined, record.kind === 'molotov');
    }
  }
  return glows;
}
