import { MathUtils } from 'three';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { FIRE_MOTION_STEP, fireCurve, fireFrameAt, fireMovement, fireStepDamping, type FireCurveKey, type FireSequence } from './fireSheetAnimation';
import { FIRE_RECEIVER_TILE, GroundFireLayout } from './groundFireLayout';
import { groundFireOutline } from './groundFireOutline';
import { incendiaryCenterGlows, incendiaryClimbingTrails, incendiaryFillGlow, incendiaryFlames, incendiaryIgnitionBurst,
  incendiaryIgnitionSpray, incendiaryTrails } from './incendiaryFlames';
import type { Point3 } from './sceneMath';
import { ageOf, clamp01, easeOut, flameSeed, generator, type Glow, GOLDEN_ANGLE, seedOf, smoothstep, TAU } from './utilityParticles';

const { lerp } = MathUtils;

export interface FireSheets {
  readonly layout: GroundFireLayout;
  readonly main: readonly FireSequence[];
  readonly molotovWarm: readonly FireSequence[];
  readonly molotovCenter: readonly FireSequence[];
  readonly molotov: readonly FireSequence[];
  readonly incendiaryOutline: readonly FireSequence[];
  readonly incendiaryCenter: readonly FireSequence[];
  readonly incendiaryFire: readonly FireSequence[];
  readonly incendiaryGas: readonly FireSequence[];
  readonly ctIgnitionBurst: readonly FireSequence[];
}

const FIRE_SHEET_MAX_ID = {
  main: 2,
  molotovWarm: 7,
  molotovCenter: 3,
  molotovOutline: 3,
  incendiaryOutline: 3,
  incendiaryCenter: 5,
  ctIgnitionBurst: 7,
} as const;

const FIRE_PROJECTILE_KIND = {
  molotov: 'molotov',
  incendiary: 'incendiary',
} as const;

const GROUND_FIRE_SPRITES_CONFIG = {
  fallbackFlames: 11,
  fallbackRadius: 150,
  fallbackSpreadRatio: 0.8,
  fallbackHashMultiplier: 31,
  fallbackHashModulus: 1_000,
  /** Billboards per burning flame: one tall in the middle, the rest around it. */
  tonguesPerFlame: 4,
  floorTolerance: 1,
  tongueHeightScale: 0.5,
  tongueWidthScale: 1.12,
  tongueIntensity: 0.81,
  floorIntensity: 0.4125,
  fireGlowRgb: [1, 0.42, 0.12] as Point3,
  noColorRgb: [0, 0, 0] as Point3,
  goldenStep: 0.61803398875,
  centerSeedOffset: 0.382,
  rollDegreesRange: [-60, 90] as const,
  damping: {
    main: fireStepDamping(0.95),
    center: fireStepDamping(0.925),
    trail: fireStepDamping(0.99),
    molotovOrigin: fireStepDamping(0.8),
  },
  kindle: {
    base: 0.35,
    gain: 0.65,
    durationSeconds: 0.4,
  },
  molotovEndCapRange: [5, 6] as const,
  molotovWarmup: {
    gain: 0.24,
    fadeRange: [2.8, 4.4] as const,
    rampRate: 5,
  },
  defaultAnchorRadius: 30,
  floorPulse: {
    base: 0.85,
    amplitude: 0.15,
    hz: 1.7,
    contactEndCapIntensity: [1.75, 0.5] as const,
    groundLiftZ: 1.5,
    groundRadiusPadding: 80,
    groundDensityBase: 0.4,
    groundDensityScale: 10,
  },
} as const;

export function groundFireSheets(atlas: UtilitySpriteAtlas | null, supportsHdr: boolean): FireSheets | undefined {
  const sequences = atlas?.sequences.filter(({ id }) => id <= FIRE_SHEET_MAX_ID.main);
  return atlas !== null && sequences?.length ? {
    layout: new GroundFireLayout(atlas.fireEdge, atlas.fireFiller),
    main: sequences,
    molotovWarm: atlas.sequences.filter(({ id }) => id <= FIRE_SHEET_MAX_ID.molotovWarm),
    molotovCenter: atlas.molotovCenter.sequences.filter(({ id }) => id <= FIRE_SHEET_MAX_ID.molotovCenter),
    molotov: atlas.molotovOutline.sequences.filter(({ id }) => id <= FIRE_SHEET_MAX_ID.molotovOutline),
    incendiaryOutline: supportsHdr ? atlas.incendiaryOutline.sequences.filter(({ id }) => id <= FIRE_SHEET_MAX_ID.incendiaryOutline) : [],
    incendiaryCenter: supportsHdr ? atlas.incendiaryOutline.sequences.filter(({ id }) => id <= FIRE_SHEET_MAX_ID.incendiaryCenter) : [],
    incendiaryFire: supportsHdr ? atlas.incendiaryOutline.sequences : [],
    incendiaryGas: atlas.incendiaryGas.sequences,
    ctIgnitionBurst: atlas.ctIgnitionBurst.sequences.filter(({ id }) => id <= FIRE_SHEET_MAX_ID.ctIgnitionBurst),
  } : undefined;
}

/** The 2D view's turn of an event-only fire, so both views place its flames alike. */
function fallbackTurn(id: string): number {
  const { fallbackHashMultiplier, fallbackHashModulus } = GROUND_FIRE_SPRITES_CONFIG;
  let sum = 0;
  for (const character of id) sum = (sum * fallbackHashMultiplier + character.charCodeAt(0)) % fallbackHashModulus;
  return sum / fallbackHashModulus * TAU;
}

/**
 * Where flames burn: the recorded ones, or, for an event-only fire, the 2D
 * view's golden-angle spread within 0.8 of the radius. Entity-backed fires
 * always carry flames (none empty over the three reference demos).
 */
export function flamePositions(record: ReplayProjectileRecord): readonly Point3[] {
  if (record.flames.length > 0) return record.flames;
  const { fallbackRadius, fallbackFlames, fallbackSpreadRatio } = GROUND_FIRE_SPRITES_CONFIG;
  const radius = record.radius ?? fallbackRadius;
  const seed = fallbackTurn(record.id);
  const [x, y, z] = record.position;
  return Array.from({ length: fallbackFlames }, (_, index) => {
    const reach = radius * fallbackSpreadRatio * Math.sqrt((index + 0.5) / fallbackFlames);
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
const fireRoll = (sample: number) => MathUtils.degToRad(lerp(GROUND_FIRE_SPRITES_CONFIG.rollDegreesRange[0], GROUND_FIRE_SPRITES_CONFIG.rollDegreesRange[1], sample));
const { main: mainDamping, center: centerDamping, trail: trailDamping, molotovOrigin: molotovOriginDamping } = GROUND_FIRE_SPRITES_CONFIG.damping;

// Seek directly to the living births of a continuous emitter with a one-second rate taper.
function emissionCount(age: number, rate: number, taper: number): number {
  const q = clamp01(age - taper);
  return rate * (Math.min(age, taper) + q * (1 - 0.5 * q));
}

function emissionTime(cycle: number, phase: number, rate: number, taper: number): number {
  const count = (cycle - phase) / rate;
  return count < taper ? count : taper + 1 - Math.sqrt(Math.max(0, 1 - 2 * (count - taper)));
}

function mainGlows(glows: Glow[], flame: Point3, seed: number, age: number, radiusScale: number, sequences: readonly FireSequence[]): void {
  const phase = generator(seed)();
  const latest = Math.floor(emissionCount(age, 1, 5) + phase);
  for (let cycle = latest; cycle >= 0; cycle--) {
    const born = emissionTime(cycle, phase, 1, 5);
    if (born < 0 || age - born >= 1.1) break;
    mainGlow(glows, flame, seed, cycle, age - born, radiusScale, sequences);
  }
}

function mainGlow(glows: Glow[], flame: Point3, seed: number, cycle: number, elapsed: number, radiusScale: number, sequences: readonly FireSequence[]): void {
  const particle = generator((seed + cycle * GROUND_FIRE_SPRITES_CONFIG.goldenStep) % 1);
  const lifespan = 1 + particle() * 0.1;
  const time = elapsed / lifespan;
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
  const roll = fireRoll(particle());
  const birthZ = flame[2] - 10 * particle() + radius * lerp(0.01, 0.1, particle());
  glows.push({
    position: [flame[0] + jitterX, flame[1] + jitterY, birthZ + fireMovement(elapsed, 0, 75, mainDamping)],
    width: size / 2, height: size, kind: 'tongue', intensity: alpha, seed: roll, time, cover: 0,
    color: [channel(117), channel(118), channel(112)], fireFrame: fireFrameAt(sequence, fireCurve(FIRE_ANIMATION, time)),
  });
}

// main_center is emitted by a sibling of main_fancy. It keeps burning while
// the primary sheet winds down, with 0.7 emissions per parent per second.
function centerGlows(glows: Glow[], point: Point3, origin: Point3, pointSeed: number, age: number, sequences: readonly FireSequence[], parentRadius: number): void {
  const seed = (pointSeed + GROUND_FIRE_SPRITES_CONFIG.centerSeedOffset) % 1;
  const phase = generator(seed)();
  const latest = Math.floor(emissionCount(age, 0.7, 6) + phase);
  const distance = Math.hypot(point[0] - origin[0], point[1] - origin[1], point[2] - origin[2]);
  const spread = clamp01((distance - 25) / 225);
  for (let cycle = latest; cycle >= 0; cycle--) {
    const born = emissionTime(cycle, phase, 0.7, 6);
    if (born < 0 || age - born >= 2) break;
    const random = generator((seed + cycle * GROUND_FIRE_SPRITES_CONFIG.goldenStep) % 1);
    const lifetime = (1 + random()) * lerp(0.75, 1, spread);
    const t = (age - born) / lifetime;
    if (t >= 1) continue;
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    const radius = MathUtils.clamp(parentRadius * lerp(1.1, 0.5, spread) * lerp(0.6, 1.2, t), 10, 55);
    const z = point[2] - 5 + 7 * random();
    const intensity = lerp(0.392, 0.588, random()) * smoothstep(0, 0.125, t) * (1 - smoothstep(0.5, 1, t));
    glows.push({
      position: [point[0], point[1], z + fireMovement(age - born, 0, 35, centerDamping)], kind: 'center', width: radius, height: radius * 2,
      seed: fireRoll(random()), time: t, intensity, cover: 0, color: [1, 0.86, 0.62], fireFrame: fireFrameAt(sequence, t),
    });
  }
}

const molotovOriginFrames: readonly FireCurveKey[] = [[0, 0, 0.88832], [0.291066, 0.25856, 1.085867], [1, 1, 0.245378]];
const molotovGasFrames: readonly FireCurveKey[] = [[0, 0, 1.583555], [0.321454, 0.50904, 1.085867], [1, 1, 1.394114]];
const linearTint = (channel: number) => ((channel / 255 + 0.055) / 1.055) ** 2.4;

/** The gas child shares the incendiary's BC3 sheet with its own birth and playback curves. */
function molotovGasGlows(
  glows: Glow[], record: ReplayProjectileRecord, age: number, life: number, sheets: FireSheets,
): void {
  const fade = 1 - smoothstep(4.4, 5.5, age);
  const sequences = sheets.incendiaryGas;
  if (fade <= 0 || !sequences.length) return;
  const end = Math.min(age, 0.9 * life);
  // Integrate the 10-to-2/s emitter over its ten-second rate curve.
  const latest = Math.floor(end * (10 - 0.4 * end));
  const ignitionSpread = lerp(2, 1, smoothstep(0.4, 1.2, age));
  const seed = seedOf(record.id);
  const [ox, oy] = record.position;
  for (let cycle = latest; cycle > 0; cycle--) {
    const born = 2 * cycle / (10 + Math.sqrt(100 - 1.6 * cycle));
    const elapsed = age - born;
    if (elapsed >= 1.5) break;
    const t = elapsed / lerp(0.75, 1.5, born % 1);
    if (t >= 1) continue;
    const random = generator((seed + (cycle + 0.5) * GROUND_FIRE_SPRITES_CONFIG.goldenStep) % 1);
    const angle = TAU * random();
    const reach = Math.cbrt(random()) * lerp(5, 50, clamp01((born - 2) / 6));
    const x = ox + reach * Math.cos(angle), y = oy + reach * Math.sin(angle);
    const floor = sheets.layout.groundAt(record.position, x, y);
    if (floor === null) continue;
    const base = lerp(24, 55, (born % 0.65) / 0.65);
    const radius = base * lerp(0.8, 1.2, t) * ignitionSpread;
    const rise = fireMovement(elapsed, 20 * random(), 250, molotovOriginDamping);
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    const tint = random();
    glows.push({
      position: [x, y, floor + 16 + 0.1 * base + rise], kind: 'molotovGas', width: radius, height: 2 * radius,
      seed: MathUtils.degToRad(lerp(-45, 45, born % 1)), time: t,
      intensity: fade * lerp(0.784, 0.98, random()) * smoothstep(0, 0.15, t) * (1 - smoothstep(0.5, 1, t)),
      cover: 0, color: [linearTint(lerp(244, 231, tint)), linearTint(lerp(237, 215, tint)), linearTint(lerp(162, 160, tint))],
      fireFrame: fireFrameAt(sequence, fireCurve(molotovGasFrames, t)),
    });
  }
}

/** The warm molotov_fire01 child emits independently of the footprint. */
function molotovOriginGlows(
  glows: Glow[], record: ReplayProjectileRecord, age: number, life: number, sheets: FireSheets,
): void {
  const fade = 1 - smoothstep(4.8, 5.7, age);
  if (fade <= 0) return;
  const seed = seedOf(record.id);
  const end = Math.min(age, life, 10);
  const latest = Math.floor(end * (10 - 0.25 * end));
  const sequences = sheets.molotovWarm;
  const [ox, oy] = record.position;
  for (let cycle = latest; cycle > 0; cycle--) {
    const born = 2 * cycle / (10 + Math.sqrt(100 - cycle));
    const elapsed = age - born;
    if (elapsed >= 1.2) break;
    const random = generator((seed + cycle * GROUND_FIRE_SPRITES_CONFIG.goldenStep) % 1);
    const t = elapsed / lerp(0.65, 1.2, random());
    if (t >= 1) continue;
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    const birthRadius = lerp(28, 45, random());
    const progress = t / (1 + (1 / 0.8 - 2) * (1 - t));
    const radius = birthRadius * lerp(1.5, 0.75, progress);
    const angle = random() * TAU;
    const distance = 8 * Math.sqrt(random());
    const x = ox + distance * Math.cos(angle), y = oy + distance * Math.sin(angle);
    const floor = sheets.layout.groundAt(record.position, x, y);
    if (floor === null) continue;
    const roll = MathUtils.degToRad(lerp(-24, 24, random()));
    const tint = random();
    const alpha = 1.6 * lerp(0.471, 0.588, random()) * fade;
    glows.push({
      position: [x, y, floor + birthRadius * 0.1 + fireMovement(elapsed, 0, 150, molotovOriginDamping)],
      kind: 'molotovWarm', width: radius, height: radius * 2,
      seed: roll, time: t, intensity: alpha * smoothstep(0, 0.08, t) * (1 - smoothstep(0.5, 1, t)), cover: 0,
      color: [linearTint(lerp(244, 235, tint)), linearTint(lerp(237, 172, tint)), linearTint(lerp(208, 95, tint))],
      fireFrame: fireFrameAt(sequence, fireCurve(molotovOriginFrames, t)),
    });
  }
}

/** The outline renderer emits two short trails per second per parent. Sample the
 * overlapping live emissions directly so seeking needs no particle history. */
function proceduralTrails(glows: Glow[], outline: ReturnType<typeof groundFireOutline>, age: number, life: number, molotov: boolean): void {
  const stop = life * 0.9;
  const opacity = molotov ? 0.75 * smoothstep(0, 0.7, life - age) : 1;
  for (const { position, heading, seed } of outline) {
    const latest = Math.floor(Math.min(age, stop) * 2 + seed);
    for (let cycle = latest; cycle >= Math.max(0, latest - 2); cycle--) {
      const born = (cycle - seed) * 0.5;
      if (born < 0) continue;
      const random = generator((seed + cycle * GROUND_FIRE_SPRITES_CONFIG.goldenStep) % 1);
      const lifetime = 0.5 + random();
      const t = (age - born) / lifetime;
      if (t >= 1) continue;
      random(); // Preserve the established procedural radius and heading samples.
      const radius = (20 + 10 * random()) * lerp(0.5, 1, t);
      const angle = heading + (random() - 0.5) * 0.6;
      const alpha = smoothstep(0, 0.075, t) * (1 - smoothstep(0.15, 1, t));
      glows.push({
        position, kind: 'proceduralOutline', width: radius * 0.84, height: radius * 2,
        seed: angle, time: t, intensity: alpha * opacity, cover: molotov ? 0.45 : 1,
        color: molotov ? [0.27, 0.045, 0.86] : [0.04, 0.78, 0.73],
      });
    }
  }
}

function molotovTrails(
  glows: Glow[], outline: ReturnType<typeof groundFireOutline>, age: number, life: number,
  sequences: readonly FireSequence[], layout: GroundFireLayout,
): void {
  const opacity = 0.75 * smoothstep(0, 0.7, life - age);
  const violet = smoothstep(0.38, 1.03, life - age);
  for (const { position, heading, seed } of outline) {
    const latest = Math.floor(Math.min(age, life * 0.9) * 2 + seed);
    if (latest < 1) continue;
    const reach = 60;
    const floor = layout.groundAt(position, position[0] - reach * Math.cos(heading), position[1] - reach * Math.sin(heading));
    for (let cycle = latest; cycle >= Math.max(1, latest - 2); cycle--) {
      const elapsed = age - (cycle - seed) / 2;
      const random = generator((seed + cycle * GROUND_FIRE_SPRITES_CONFIG.goldenStep) % 1);
      const t = elapsed / lerp(0.5, 1.5, random());
      if (t >= 1) continue;
      const sequence = sequences[Math.floor(random() * sequences.length)]!;
      const radius = lerp(20, 30, random()) * lerp(0.5, 1, t / (1 + (1 / 0.85 - 2) * (1 - t)));
      const drift = floor === null ? 0 : Math.min(reach, fireMovement(elapsed, 50, 0, trailDamping));
      const rise = fireMovement(elapsed, 0, 20, trailDamping) + ((floor ?? position[2]) - position[2]) * drift / reach;
      // RenderTrails' previous point follows the contact normal. Its distance
      // includes the seeded offset even when horizontal motion is blocked.
      const horizontal = 5 + drift + 0.1 * elapsed / FIRE_MOTION_STEP;
      const distance = Math.hypot(horizontal, rise);
      const length = Math.min(80, 1.18 * distance * lerp(0.75, 1.2, random()));
      const alpha = smoothstep(0, lerp(0.05, 0.10, random()), t) * (1 - smoothstep(1 - lerp(0.80, 0.90, random()), 1, t));
      const warming = smoothstep(0.6, 1, t);
      glows.push({
        position: [position[0], position[1], position[2] + 5],
        kind: 'outline', width: Math.min(1.18 * radius, length * 0.5), height: length,
        seed: heading, trailLift: rise / distance, trailViolet: violet, time: t, intensity: alpha * opacity, cover: 0.45,
        color: [1, 1 - 0.74 * warming, 1 - warming], fireFrame: fireFrameAt(sequence, t),
      });
    }
  }
}

function proceduralTongues(glows: Glow[], flame: Point3, seed: number, age: number, kindle: number): void {
  const { tonguesPerFlame, tongueWidthScale, tongueHeightScale, tongueIntensity, noColorRgb } = GROUND_FIRE_SPRITES_CONFIG;
  const random = generator(seed);
  for (let tongue = 0; tongue < tonguesPerFlame; tongue += 1) {
    const angle = random() * TAU;
    const reach = tongue === 0 ? 0 : 10 + 16 * random();
    const phase = random();
    const rate = 1.3 + random() * 1.2;
    const flicker = 0.78 + 0.22 * Math.sin(TAU * (age * rate + phase));
    glows.push({
      position: [flame[0] + Math.cos(angle) * reach, flame[1] + Math.sin(angle) * reach, flame[2] + 2],
      width: (tongue === 0 ? 30 : 18 + 8 * random()) * kindle * tongueWidthScale,
      height: (tongue === 0 ? 85 : 45 + 30 * random()) * kindle * flicker * tongueHeightScale,
      kind: 'tongue', intensity: (0.8 + 0.2 * flicker) * tongueIntensity, seed: (seed + tongue * 0.37) % 1,
      time: age + phase * 10, cover: 0.6, color: noColorRgb,
    });
  }
}

/** Several swaying tongues per flame, and the fire's light on the floor. */
export function fireGlows(
  record: ReplayProjectileRecord, tick: number, tickRate: number, sheets?: FireSheets, siteBirths?: ReadonlyMap<string, number>,
  ignitionHeading = 0,
): readonly Glow[] {
  const cfg = GROUND_FIRE_SPRITES_CONFIG;
  const flames = flamePositions(record);
  const { age, life } = ageOf(record, tick, tickRate);
  const kindle = cfg.kindle.base + cfg.kindle.gain * easeOut(age / cfg.kindle.durationSeconds);
  const molotov = record.kind === FIRE_PROJECTILE_KIND.molotov;
  const incendiary = record.kind === FIRE_PROJECTILE_KIND.incendiary;
  const endCap = molotov ? smoothstep(cfg.molotovEndCapRange[0], cfg.molotovEndCapRange[1], age) : 0;
  const spriteRadius = sheets === undefined ? 0 : kindle * fireCurve(FIRE_RADIUS_END, age) * (1 - 0.5 * endCap);
  const molotovCenter = molotov ? sheets?.molotovCenter : undefined;
  // Ground cards become visible shortly after contact. Ramp their phase in
  // without moving the recorded birth or shifting the established burn.
  const warmup = molotov ? cfg.molotovWarmup.gain * (1 - smoothstep(cfg.molotovWarmup.fadeRange[0], cfg.molotovWarmup.fadeRange[1], age)) : 0;
  const glows: Glow[] = [];
  const layout = (incendiary || molotov) && record.flames.length > 0
    ? sheets?.layout.at(flames, molotov ? 'replay' : 'incendiary') : undefined;
  if (sheets) {
    const anchors = layout?.filler ?? flames.map((position) => ({
      position,
      site: position.join(','),
      seed: flameSeed(position),
      radius: cfg.defaultAnchorRadius,
    }));
    // Only the Molotov filler spawns main_fancy. The incendiary's warm sheets
    // are siblings under incendiary_fire01 and emit from its origin.
    if (incendiary) {
      if (tick >= record.start_tick) {
        incendiaryIgnitionBurst(glows, record, age, sheets, ignitionHeading);
        incendiaryIgnitionSpray(glows, record, age, sheets, ignitionHeading);
      }
      incendiaryFlames(glows, record, age, life, sheets);
    }
    if (molotov) {
      molotovOriginGlows(glows, record, age, life, sheets);
      molotovGasGlows(glows, record, age, life, sheets);
    }
    for (const { position, site, seed, radius } of anchors) {
      if (incendiary) {
        if (sheets.incendiaryCenter.length) {
          const center = sheets.layout.incendiaryCenterAt(position, record.position);
          incendiaryCenterGlows(glows, center, record.position, seed, age, life, radius, sheets.incendiaryCenter);
          incendiaryFillGlow(glows, position, seed, age, life, radius, sheets.incendiaryOutline);
        }
      } else {
        const siteAge = Math.max(0, (tick - (siteBirths?.get(site) ?? record.start_tick)) / tickRate);
        const emitterAge = warmup > 0 ? siteAge + (1 - Math.exp(-cfg.molotovWarmup.rampRate * siteAge)) * warmup : siteAge;
        mainGlows(glows, position, seed, emitterAge, spriteRadius, sheets.main);
        if (molotovCenter?.length) centerGlows(glows, position, record.position, seed, emitterAge, molotovCenter, radius);
      }
    }
  } else {
    for (const flame of flames) proceduralTongues(glows, flame, flameSeed(flame), age, kindle);
  }
  const fp = cfg.floorPulse;
  const pulse = fp.base + fp.amplitude * Math.sin(TAU * age * fp.hz);
  if (molotov && sheets && layout) {
    for (const { position, weights } of sheets.layout.receiversAt(flames)) {
      glows.push({
        position, width: FIRE_RECEIVER_TILE / 2, height: 0, kind: 'groundContact',
        intensity: cfg.floorIntensity * pulse * lerp(fp.contactEndCapIntensity[0], fp.contactEndCapIntensity[1], endCap),
        seed: 0, time: age, cover: 0, color: cfg.fireGlowRgb, receiverWeights: weights,
      });
    }
  } else {
    const floors: Point3[][] = [];
    for (const flame of flames.toSorted((a, b) => a[2] - b[2])) {
      const floor = floors.at(-1);
      if (floor && flame[2] - floor[0]![2] <= cfg.floorTolerance) floor.push(flame);
      else floors.push([flame]);
    }
    for (const floor of floors.length === 1 ? [flames] : floors) {
      const middle = centroid(floor);
      const reach = Math.max(...floor.map((flame) => Math.hypot(flame[0] - middle[0], flame[1] - middle[1])));
      glows.push({
        position: [middle[0], middle[1], middle[2] + fp.groundLiftZ],
        width: (reach + fp.groundRadiusPadding) * kindle,
        height: 0,
        kind: 'ground',
        intensity: cfg.floorIntensity * pulse * Math.min(1, fp.groundDensityBase + floor.length / fp.groundDensityScale),
        seed: seedOf(floors.length === 1 ? record.id : `${record.id}:${middle[2]}`),
        time: age,
        cover: 0,
        color: cfg.fireGlowRgb,
      });
    }
  }
  // Draw the alpha-blended fringe over the core and its additive pool of light.
  if (molotov || incendiary) {
    const outline = layout?.edge ?? groundFireOutline(flames);
    if (incendiary && sheets?.incendiaryOutline.length) {
      incendiaryTrails(glows, outline, age, life, sheets.incendiaryOutline, sheets.layout);
      if (layout) incendiaryClimbingTrails(glows, sheets.layout.climbingAt(flames), age, life, sheets.incendiaryOutline);
    } else if (molotov && sheets?.molotov.length) {
      molotovTrails(glows, outline, age, life, sheets.molotov, sheets.layout);
    } else {
      proceduralTrails(glows, outline, age, life, molotov);
    }
  }
  return glows;
}
