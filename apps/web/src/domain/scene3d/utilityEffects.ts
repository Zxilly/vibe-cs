/**
 * Utility in the 3D replay: grenades in flight and the effects they leave.
 * Every picture is a pure function of the projectile record and the tick, so
 * scrubbing to a tick twice draws the same frame and a paused replay holds
 * still. Layouts are in Source units (Z up); the effect objects convert.
 *
 * Smoke and explosion smoke are lit, alpha-blended puffs; flames, fireballs,
 * the flash and decoy sparks are additive glows. Both are instanced quads that
 * face the camera in their vertex shader, so orbiting a paused replay needs no
 * update here. Puffs soften against the opaque scene depth.
 */
import {
  Box3, CustomBlending, type Data3DTexture, DataTexture, DoubleSide, Frustum, Group, InstancedBufferAttribute, InstancedBufferGeometry,
  type Camera, type DepthTexture, type IUniform, type Texture, LinearMipmapLinearFilter, MathUtils, Matrix4, Mesh, type Object3D, OneFactor, OneMinusSrcAlphaFactor, PlaneGeometry, RepeatWrapping, ShaderMaterial, Sphere, Vector2, Vector3, Vector4,
} from 'three';

import type { MapLighting, MapScene } from '../../data/mapSceneBinary';
import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { mapActorProbeUniforms } from './mapActorProbes';
import { tonemapCurve } from './mapSceneMath';
import { createTexture } from './mapSceneTextures';
import { GLOW_FRAGMENT, GLOW_VERTEX, PUFF_FRAGMENT, PUFF_VERTEX, SPRITE_PULL } from './utilityEffectShaders';
import { type Point3, sourcePoint } from './sceneMath';
import { SmokeBlastField, type SmokeBlast } from './smokeBlast';
import { SMOKE_CELL, SMOKE_EDGE, SmokeRiseCache, smokeVoxelDensity } from './smokeGrid';
import { SmokeSunShadows } from './smokeSunShadows';
import { SmokeVolume, createSmokeNoise, smokeTint } from './smokeVolume';
import { utilityLook } from './utilityLook';

/* ── shared numbers ───────────────────────────────────────────────────── */

/** A number in [0, 1) that differs between two ids and never changes for one. */
export function seedOf(text: string): number {
  let hash = 2_166_136_261;
  for (let index = 0; index < text.length; index += 1) hash = Math.imul(hash ^ text.charCodeAt(index), 16_777_619);
  return (hash >>> 0) / 2 ** 32;
}

/** Mulberry32 over a seed: the same sequence for the same seed. */
function generator(seed: number): () => number {
  let state = Math.floor(seed * 2 ** 32) >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 2 ** 32;
  };
}

const clamp01 = (value: number) => Math.min(1, Math.max(0, value));
const smoothstep = (from: number, to: number, value: number) => { const t = clamp01((value - from) / (to - from)); return t * t * (3 - 2 * t); };
const easeOut = (value: number) => 1 - (1 - clamp01(value)) ** 3;
const { lerp } = MathUtils;
/** The angle that spreads points over a disc without lining them up. */
const GOLDEN_ANGLE = 2.399963;
const TAU = Math.PI * 2;

/** Seconds since the record began, and its whole length. */
function ageOf(record: ReplayProjectileRecord, tick: number, tickRate: number) {
  return { age: Math.max(0, (tick - record.start_tick) / tickRate), life: Math.max(1 / tickRate, (record.end_tick - record.start_tick) / tickRate) };
}

/* ── puffs ────────────────────────────────────────────────────────────── */

export interface Puff {
  readonly position: Point3;
  /** Half the quad's width. */
  readonly size: number;
  readonly alpha: number;
  /** Albedo, grey. */
  readonly shade: number;
  /** Linear tint with unit luminance. */
  readonly tint?: Point3;
  readonly seed: number;
  /** Turn of the noise inside the quad, radians. */
  readonly spin: number;
  /** 0 dense to 1 eaten away. */
  readonly thin: number;
  /** Source Z of the floor the puff softens against; -Infinity for none. */
  readonly ground: number;
  readonly disc: boolean;
}

export const SMOKE_GROW_SECONDS = 1;
// The recorded occupied grid appears before the visible smoke begins expanding.
const SMOKE_VOLUME_ONSET_SECONDS = 0.5;
const SMOKE_RISE_PHASES = 32;
const SMOKE_RISE_OPACITY_GAIN = 1.8;
const smokeRiseWeights = Array.from({ length: SMOKE_RISE_PHASES }, (_, phase) => {
  const progress = phase / SMOKE_RISE_PHASES;
  // Measure from the detonation so the front keeps rising as new shapes arrive.
  const front = SMOKE_CELL * (0.5 + 7 * progress ** 1.35);
  const feather = 0.68 * SMOKE_CELL;
  const unlock = smoothstep(0.8, 1, progress);
  return Array.from({ length: SMOKE_EDGE }, (_, layer) => {
    const height = (layer - (SMOKE_EDGE - 1) / 2) * SMOKE_CELL;
    return 1 - (1 - unlock) * smoothstep(front - feather, front + feather, height);
  });
});
// The Mirage network journals enter their terminal phase about three seconds before expiry.
export const SMOKE_FADE_SECONDS = 3;
const SMOKE_PUFFS = 30;
/** Light grey; the map's light and tonemap make the final colour. */
const SMOKE_ALBEDO = 0.6;

/** Growth 0 → 1 over the first second (fast, then settling); density 1 → 0 over the last three. */
export function smokeEnvelope(age: number, life: number): { readonly growth: number; readonly density: number } {
  return { growth: easeOut(age / SMOKE_GROW_SECONDS), density: smoothstep(0, SMOKE_FADE_SECONDS, life - age) };
}

interface PuffSlot { readonly x: number; readonly y: number; readonly z: number; readonly size: number; readonly core: boolean; readonly phase: readonly [number, number, number, number] }

/**
 * Where the puffs of one cloud sit, in units of its radius around its centre:
 * an even, jittered shell over the top and sides with a few puffs inside.
 */
export function smokeLayout(seed: number): readonly PuffSlot[] {
  const random = generator(seed);
  return Array.from({ length: SMOKE_PUFFS }, (_, index) => {
    const core = index % 5 === 4;
    const height = 1 - (index + random() * 0.6) / SMOKE_PUFFS * 1.3;
    const ring = Math.sqrt(Math.max(0, 1 - height * height));
    const angle = index * GOLDEN_ANGLE + random() * 0.7;
    const reach = core ? 0.2 + 0.25 * random() : 0.66 + 0.12 * random();
    return {
      x: Math.cos(angle) * ring * reach, y: Math.sin(angle) * ring * reach, z: height * reach,
      size: core ? 0.6 + 0.12 * random() : 0.4 + 0.16 * random(), core,
      phase: [random() * TAU, random() * TAU, random() * TAU, random() * TAU],
    };
  });
}

/** A smoke cloud ~radius wide, sitting on the floor under its detonation point. */
export function smokePuffs(record: ReplayProjectileRecord, tick: number, tickRate: number): readonly Puff[] {
  const radius = record.radius ?? 144;
  const { age, life } = ageOf(record, tick, tickRate);
  const { growth, density } = smokeEnvelope(age, life);
  if (density <= 0) return [];
  const seed = seedOf(record.id);
  const spread = (0.3 + 0.7 * growth) * (1 + 0.15 * (1 - density));
  const grown = (0.35 + 0.65 * growth) * (1 + 0.2 * (1 - density));
  const [x, y, ground] = record.position;
  const centre = ground + radius * 0.4 * (0.4 + 0.6 * growth);
  const tint = smokeTint(record.smoke_color);
  return smokeLayout(seed).map((slot, index) => {
    const drift = radius * 0.035;
    const size = radius * slot.size * grown * (1 + 0.06 * Math.sin(age * 0.3 + slot.phase[3]));
    const z = centre + radius * 0.62 * slot.z * spread + drift * Math.sin(age * 0.37 + slot.phase[2]);
    return {
      position: [
        x + radius * slot.x * spread + drift * Math.sin(age * 0.41 + slot.phase[0]),
        y + radius * slot.y * spread + drift * Math.sin(age * 0.33 + slot.phase[1]),
        Math.max(z, ground + size * 0.3),
      ],
      size,
      alpha: (slot.core ? 0.95 : 0.88) * density ** 0.6,
      shade: SMOKE_ALBEDO * (0.84 + 0.16 * clamp01(slot.z + 0.5)),
      tint,
      seed: (seed + index * 0.618_034) % 1,
      spin: slot.phase[0] + age * 0.06 * (index % 2 === 0 ? 1 : -1),
      thin: 1 - density,
      ground,
      disc: false,
    };
  });
}

/* ── glows ────────────────────────────────────────────────────────────── */

/** A flame tongue standing on its base, a camera-facing burst, or light lying on the floor. */
export type GlowKind = 'tongue' | 'sprite' | 'ground' | 'heFlare';
/** The shader's number for each kind. */
const GLOW_KIND: Readonly<Record<GlowKind, number>> = { tongue: 0, sprite: 1, ground: 2, heFlare: 3 };

type FireSequence = UtilitySpriteAtlas['sequences'][number];
type FireFrame = FireSequence['frames'][number];

export interface Glow {
  readonly fireFrame?: FireFrame;
  /** The base of a tongue, the centre of anything else. */
  readonly position: Point3;
  readonly width: number;
  readonly height: number;
  readonly kind: GlowKind;
  readonly intensity: number;
  readonly seed: number;
  /** Seconds the shader scrolls its noise by. */
  readonly time: number;
  /** 0 only adds light; towards 1 it also covers what is behind. */
  readonly cover: number;
  /** Linear light. */
  readonly color: Point3;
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
const FIREBALL: Point3 = [1, 0.45, 0.12];
const FLASH: Point3 = [0.78, 0.88, 1];
const SPARK: Point3 = [1, 0.82, 0.5];
const NO_COLOR: Point3 = [0, 0, 0];
const WHITE_TINT = smokeTint(undefined);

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

/** A flame keeps its look while others appear and die: it is seeded by where it stands. */
const flameSeed = (flame: Point3) => seedOf(flame.map((value) => Math.round(value)).join(','));

const centroid = (points: readonly Point3[]): Point3 => {
  const sum = points.reduce<[number, number, number]>((total, point) => [total[0] + point[0], total[1] + point[1], Math.min(total[2], point[2])], [0, 0, Infinity]);
  return [sum[0] / points.length, sum[1] / points.length, sum[2]];
};

type FireCurveKey = readonly [time: number, value: number, slope: number];
// Both groundfire_main_fancy effects author these Hermite curves for sheet playback and radius.
const FIRE_ANIMATION: readonly FireCurveKey[] = [[0, 0, 1.239467], [0.99957, 1, 0.582248]];
const FIRE_RADIUS_END: readonly FireCurveKey[] = [
  [6, 1, -0.195962], [6.420981, 0.917504, -0.545001], [7.10021, 0.400384, -0.454399], [8, 0.2, -0.222701],
];

function fireCurve(keys: readonly FireCurveKey[], age: number): number {
  let left = keys[0]!;
  if (age <= left[0]) return left[1];
  for (let i = 1; i < keys.length; i++) {
    const right = keys[i]!;
    if (age <= right[0]) {
      const duration = right[0] - left[0];
      const t = (age - left[0]) / duration;
      return lerp(left[1], right[1], t * t * (3 - 2 * t))
        + duration * t * (1 - t) * (left[2] * (1 - t) - right[2] * t);
    }
    left = right;
  }
  return left[1];
}

function fireFrameAt(sequence: FireSequence, age: number): FireFrame {
  let time = fireCurve(FIRE_ANIMATION, age) * sequence.totalTime;
  for (const frame of sequence.frames) {
    if (time < frame.duration) return frame;
    time -= frame.duration;
  }
  return sequence.frames[sequence.frames.length - 1]!;
}

function fireSprites(glows: Glow[], flame: Point3, age: number, radiusScale: number, sequences: readonly FireSequence[]): void {
  const seed = flameSeed(flame);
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
    width: size / 2, height: size, kind: 'tongue', intensity: alpha, seed, time, cover: 0,
    color: [channel(117), channel(118), channel(112)], fireFrame: fireFrameAt(sequence, time),
  });
}

/** Several swaying tongues per flame, and the fire's light on the floor. */
export function fireGlows(record: ReplayProjectileRecord, tick: number, tickRate: number, sequences?: readonly FireSequence[]): readonly Glow[] {
  const flames = flamePositions(record);
  const { age } = ageOf(record, tick, tickRate);
  const kindle = 0.35 + 0.65 * easeOut(age / 0.4);
  const spriteRadius = sequences === undefined ? 0 : kindle * fireCurve(FIRE_RADIUS_END, age);
  const glows: Glow[] = [];
  for (const flame of flames) {
    if (sequences !== undefined) {
      fireSprites(glows, flame, age, spriteRadius, sequences);
      continue;
    }
    const seed = flameSeed(flame);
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
  return glows;
}

// Ordinary and smoke-brief HE roots each emit one particle_flare_001 at the detonation.
const HE_FLARE_TINT: Point3 = [0.991102, 0.341914, 0.111932]; // [254,158,94] sRGB

function heFlare(record: ReplayProjectileRecord, age: number, smokeCover: number): Glow | null {
  const duration = lerp(0.25, 0.1875, smokeCover);
  if (age >= duration) return null;
  const t = age / duration;
  const random = generator(seedOf(record.id));
  const angle = random() * TAU;
  const radius = 2 + random();
  const biased = t / ((1 / 0.55 - 2) * (1 - t) + 1);
  const fadeStart = lerp(0.5, 0, smokeCover);
  return {
    position: record.position, width: radius * lerp(10, 15, biased) * 6, height: 0,
    kind: 'heFlare', intensity: 1 - clamp01((t - fadeStart) / (1 - fadeStart)), seed: angle, time: age,
    cover: 1, color: HE_FLARE_TINT,
  };
}

/** The visible fireball is shorter and more compact when the blast starts inside smoke. */
export function explosionGlows(
  record: ReplayProjectileRecord, tick: number, tickRate: number, smokeCover = 0, nativeFlare = false,
): readonly Glow[] {
  const { age, life } = ageOf(record, tick, tickRate);
  const t = clamp01(age / life);
  const radius = record.radius ?? 120;
  const seed = seedOf(record.id);
  const fade = 1 - smoothstep(lerp(0.12, 0.08, smokeCover), lerp(0.8, 0.42, smokeCover), t);
  const ball = radius * (lerp(0.35, 0.26, smokeCover) + lerp(0.75, 0.34, smokeCover) * easeOut(t / 0.35));
  const core = radius * (lerp(0.25, 0.18, smokeCover) + lerp(0.3, 0.16, smokeCover) * easeOut(t / 0.2));
  const cover = lerp(1, fade, smokeCover);
  const [x, y, z] = record.position;
  const glows: Glow[] = [
    { position: [x, y, z + ball * lerp(0.4, 0.23, smokeCover)], width: ball, height: 0, kind: 'sprite',
      intensity: 1.1 * fade, seed, time: age, cover: 0.35 * cover, color: FIREBALL },
  ];
  if (nativeFlare) {
    const flash = heFlare(record, age, smokeCover);
    if (flash !== null) glows.push(flash);
  } else {
    glows.push({ position: [x, y, z + core * lerp(0.4, 0.25, smokeCover)], width: core, height: 0, kind: 'sprite',
      intensity: 0.8 * (1 - smoothstep(0, lerp(0.35, 0.27, smokeCover), t)), seed, time: age, cover: 0.2 * cover, color: FIREBALL });
  }
  return glows;
}

export function explosionPuffs(
  record: ReplayProjectileRecord, tick: number, tickRate: number, smokeCover = 0,
): readonly Puff[] {
  const { age, life } = ageOf(record, tick, tickRate);
  const t = clamp01(age / life);
  const radius = record.radius ?? 120;
  const seed = seedOf(record.id);
  const random = generator(seed);
  const [x, y, z] = record.position;
  return Array.from({ length: 8 }, (_, index) => {
    const angle = index * GOLDEN_ANGLE + random();
    const lift = random() * lerp(1, 0.68, smokeCover) - lerp(0.3, 0.28, smokeCover);
    const out = radius * (lerp(0.15, 0.13, smokeCover) + lerp(0.55, 0.43, smokeCover) * easeOut(t / 0.6)) * (0.6 + 0.4 * random());
    return {
      position: [x + Math.cos(angle) * out, y + Math.sin(angle) * out, z + 10 + lift * out],
      size: radius * (lerp(0.2, 0.16, smokeCover) + lerp(0.45, 0.29, smokeCover) * easeOut(t)) * (0.8 + 0.4 * random()),
      alpha: 0.85 * smoothstep(0.08, 0.3, t) * (1 - smoothstep(0.55, 1, t)),
      // Usually thrown to the floor: soften against a floor a little under it.
      shade: 0.16, seed: (seed + index * 0.618_034) % 1, spin: angle, thin: smoothstep(0.5, 1, t) * 0.6, ground: z - 20, disc: false,
    };
  });
}

/** Flash: a white-blue burst that is gone in a fraction of a second. */
export function flashGlows(record: ReplayProjectileRecord, tick: number, tickRate: number): readonly Glow[] {
  const { age, life } = ageOf(record, tick, tickRate);
  const t = clamp01(age / life);
  const seed = seedOf(record.id);
  const strength = Math.exp(-t * 5) * smoothstep(0, 0.03, t + 0.01);
  return [
    { position: record.position, width: 120 + 160 * easeOut(t / 0.3), height: 0, kind: 'sprite', intensity: 1.6 * strength, seed, time: age, cover: 0, color: FLASH },
    { position: record.position, width: 40 + 30 * t, height: 0, kind: 'sprite', intensity: 3 * strength, seed, time: age, cover: 0, color: FLASH },
  ];
}

const DECOY_SLOT_SECONDS = 0.45;
const DECOY_POP_SECONDS = 0.16;

/** Decoy: a pop of sparks at irregular, seeded moments, like the gunfire it fakes. */
export function decoyGlows(record: ReplayProjectileRecord, tick: number, tickRate: number): readonly Glow[] {
  const { age } = ageOf(record, tick, tickRate);
  const seed = seedOf(record.id);
  const slot = Math.floor(age / DECOY_SLOT_SECONDS);
  const glows: Glow[] = [];
  for (const index of [slot - 1, slot]) {
    if (index < 0) continue;
    const random = generator((seed + index * 0.754_877) % 1);
    if (random() > 0.6) continue;
    const since = age - (index * DECOY_SLOT_SECONDS + random() * (DECOY_SLOT_SECONDS - DECOY_POP_SECONDS));
    if (since < 0 || since > DECOY_POP_SECONDS) continue;
    const t = since / DECOY_POP_SECONDS;
    const [x, y, z] = record.position;
    glows.push({ position: [x, y, z + 6], width: 22 * (1 - t * 0.5), height: 0, kind: 'sprite', intensity: 1.4 * (1 - t), seed, time: age, cover: 0.2, color: SPARK });
    for (let spark = 0; spark < 5; spark += 1) {
      const angle = random() * TAU;
      const rise = random();
      const travel = 18 + 26 * random();
      glows.push({
        position: [x + Math.cos(angle) * travel * t, y + Math.sin(angle) * travel * t, z + 6 + (rise * 30 - 40 * t) * t],
        width: 5 + 4 * (1 - t), height: 0, kind: 'sprite', intensity: 1.2 * (1 - t), seed, time: age, cover: 0.3, color: SPARK,
      });
    }
  }
  return glows;
}

/** The pictures of one effect record at a tick. */
export function effectParts(
  record: ReplayProjectileRecord, tick: number, tickRate: number, smokeCover = 0, fireSequences?: readonly FireSequence[], nativeHe = false,
): { readonly puffs: readonly Puff[]; readonly glows: readonly Glow[] } {
  switch (utilityLook(record.kind)) {
    case 'smoke': return { puffs: record.smoke_voxels === undefined ? smokePuffs(record, tick, tickRate) : [], glows: [] };
    case 'fire': return { puffs: [], glows: fireGlows(record, tick, tickRate, fireSequences) };
    case 'he': return { puffs: explosionPuffs(record, tick, tickRate, smokeCover), glows: explosionGlows(record, tick, tickRate, smokeCover, nativeHe) };
    case 'flash': return { puffs: [], glows: flashGlows(record, tick, tickRate) };
    case 'decoy': return { puffs: [], glows: decoyGlows(record, tick, tickRate) };
    case null: return { puffs: [], glows: [] };
  }
}

function blastSmokeCover(
  blast: ReplayProjectileRecord, projectiles: readonly ReplayProjectileRecord[], tickRate: number,
): number {
  let cover = 0;
  for (const smoke of projectiles) {
    if (!smoke.active || smoke.smoke_voxels === undefined
      || smoke.start_tick > blast.start_tick || smoke.end_tick < blast.start_tick) continue;
    const { age, life } = ageOf(smoke, blast.start_tick, tickRate);
    const growth = smoothstep(SMOKE_VOLUME_ONSET_SECONDS, SMOKE_GROW_SECONDS, age);
    const density = smokeEnvelope(age, life).density;
    const covered = smokeVoxelDensity(smoke.smoke_voxels, smoke.position, blast.position) * growth * density;
    cover = Math.max(cover, covered);
    if (cover === 1) break;
  }
  return cover;
}

/** A flying grenade turns about a seeded axis at a fixed rate from its throw. */
export function grenadeSpin(record: ReplayProjectileRecord, tick: number, tickRate: number): { readonly axis: Point3; readonly angle: number } {
  const random = generator(seedOf(record.id));
  const theta = random() * TAU;
  const lean = random() * 0.6 - 0.3;
  const flat = Math.sqrt(1 - lean * lean);
  return { axis: [Math.cos(theta) * flat, Math.sin(theta) * flat, lean], angle: ((tick - record.start_tick) / tickRate) * TAU * 1.6 };
}

/* ── GPU objects ──────────────────────────────────────────────────────── */

/**
 * The object drawn for a grenade in flight, centred on its origin. The module places and turns it, and calls the
 * factory once per grenade until `remakeGrenades`.
 */
export type GrenadeFactory = (projectile: ReplayProjectileRecord) => Object3D;

const EFFECT_NOISE_EDGE = 256;
let effectNoiseTable: Uint8Array<ArrayBuffer> | undefined;

/** Two bands of tileable value noise in red and green. */
function effectNoiseData(): Uint8Array<ArrayBuffer> {
  const size = EFFECT_NOISE_EDGE;
  const lattice = (cells: number, seed: number) => {
    const random = generator(seed);
    const values = Float32Array.from({ length: cells * cells }, () => random());
    const currentCell = new Uint16Array(size), nextCell = new Uint16Array(size);
    const weight = new Float64Array(size);
    for (let i = 0; i < size; i += 1) {
      const offset = i / size * cells;
      const cell = Math.floor(offset);
      currentCell[i] = cell;
      nextCell[i] = (cell + 1) % cells;
      const fraction = offset - cell;
      weight[i] = fraction * fraction * (3 - 2 * fraction);
    }
    // Resolve horizontal interpolation once per lattice row.
    const horizontal = new Float64Array(size * cells);
    for (let y = 0; y < cells; y += 1) {
      for (let x = 0; x < size; x += 1) {
        const left = values[y * cells + currentCell[x]!]!;
        const right = values[y * cells + nextCell[x]!]!;
        horizontal[y * size + x] = left + (right - left) * weight[x]!;
      }
    }
    return (x: number, y: number) => {
      const top = horizontal[currentCell[y]! * size + x]!;
      const bottom = horizontal[nextCell[y]! * size + x]!;
      return top + (bottom - top) * weight[y]!;
    };
  };
  const coarse = lattice(4, 0.11), middle = lattice(8, 0.23), fine = lattice(16, 0.37), grain = lattice(32, 0.41);
  const data = new Uint8Array(size * size * 4);
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      const a = coarse(x, y), b = middle(x, y), c = fine(x, y), d = grain(x, y);
      const at = (y * size + x) * 4;
      data[at] = Math.round(255 * (a * 0.6 + b * 0.3 + c * 0.1));
      data[at + 1] = Math.round(255 * (b * 0.5 + c * 0.3 + d * 0.2));
      data[at + 3] = 255;
    }
  }
  return data;
}

function noiseTexture(): DataTexture {
  const texture = new DataTexture(effectNoiseTable ??= effectNoiseData(), EFFECT_NOISE_EDGE, EFFECT_NOISE_EDGE);
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.generateMipmaps = true;
  texture.needsUpdate = true;
  return texture;
}

/** One instanced quad mesh whose instances are rewritten on every tick. */
class InstanceLayer<T> {
  readonly mesh: Mesh<InstancedBufferGeometry, ShaderMaterial>;
  private arrays: Float32Array[] = [];
  private capacity = 0;

  constructor(
    material: ShaderMaterial,
    private readonly attributes: readonly (readonly [string, number])[],
    private readonly write: (item: T, arrays: readonly Float32Array[], index: number, centre: Point3) => number,
  ) {
    this.mesh = new Mesh(new InstancedBufferGeometry(), material);
  }

  /** Instances around `centre`, the Source point at the mesh's origin. */
  set(items: readonly T[], centre: Point3): void {
    this.mesh.visible = items.length > 0;
    if (items.length === 0) return;
    if (items.length > this.capacity) {
      this.capacity = Math.max(8, 2 ** Math.ceil(Math.log2(items.length)));
      const geometry = new InstancedBufferGeometry();
      geometry.setIndex(QUAD.index!.clone());
      geometry.setAttribute('position', QUAD.getAttribute('position').clone());
      this.arrays = this.attributes.map(([name, size]) => {
        const array = new Float32Array(this.capacity * size);
        geometry.setAttribute(name, new InstancedBufferAttribute(array, size));
        return array;
      });
      geometry.boundingSphere = new Sphere();
      this.mesh.geometry.dispose();
      this.mesh.geometry = geometry;
    }
    let reach = 0;
    items.forEach((item, index) => { reach = Math.max(reach, this.write(item, this.arrays, index, centre)); });
    const geometry = this.mesh.geometry;
    for (const [name] of this.attributes) geometry.getAttribute(name).needsUpdate = true;
    geometry.instanceCount = items.length;
    geometry.boundingSphere!.set(ORIGIN, reach);
  }

  dispose(): void { this.mesh.geometry.dispose(); }
}

const QUAD = new PlaneGeometry(1, 1);
const ORIGIN = new Vector3();

/** One effect record on screen: puffs and glows around its position. */
interface EffectVisual {
  readonly group: Group;
  readonly puffs: InstanceLayer<Puff>;
  readonly glows: InstanceLayer<Glow>;
  /** This tick's puffs and the record position they are written around. */
  shown: { readonly puffs: readonly Puff[]; readonly centre: Point3 };
}

interface FlyingVisual { readonly object: Object3D; readonly scale: Vector3 }

/** Puffs ordered by distance from a world (Three) point, farthest first. */
function farToNear(puffs: readonly Puff[], eye: Vector3): readonly Puff[] {
  const distance = ({ position: [x, y, z] }: Puff) => (x - eye.x) ** 2 + (z - eye.y) ** 2 + (-y - eye.z) ** 2;
  return puffs.map((puff) => ({ puff, away: distance(puff) })).sort((a, b) => b.away - a.away).map(({ puff }) => puff);
}

/** World offset of a Source point from the effect's centre, Three axes. */
function relative(point: Point3, centre: Point3, out: Float32Array, at: number): number {
  const [x, y, z] = sourcePoint([point[0] - centre[0], point[1] - centre[1], point[2] - centre[2]]);
  out[at] = x; out[at + 1] = y; out[at + 2] = z;
  return Math.hypot(x, y, z);
}

/** Ambient light of the puffs, linear; tuned against the maps' sun and tonemap. */
const AMBIENT: Point3 = [0.6, 0.61, 0.64];
/** Without a map: a neutral sun and an identity tonemap, x (0 x + 1) / (x (0 x + 0) + 1). */
const NO_MAP_TONE = { curve: new Vector4(0, 1, 0, 0), range: new Vector4(1, 1, 16, 1) };

function glowMaterial(uniforms: Record<string, IUniform>, defines: Record<string, string> = {}): ShaderMaterial {
  return new ShaderMaterial({
    uniforms, defines, vertexShader: GLOW_VERTEX, fragmentShader: GLOW_FRAGMENT,
    // Premultiplied colour lets an emissive sprite add light or cover the scene with its authored alpha.
    transparent: true, depthWrite: false, side: DoubleSide,
    blending: CustomBlending, blendSrc: OneFactor, blendDst: OneMinusSrcAlphaFactor,
  });
}

export class UtilityEffects {
  readonly root = new Group();
  private readonly noise = noiseTexture();
  private readonly lighting = {
    toneCurve: { value: NO_MAP_TONE.curve.clone() },
    toneRange: { value: NO_MAP_TONE.range.clone() },
    sunDirection: { value: new Vector3(0, 1, 0) },
    sunColor: { value: new Vector3(1, 1, 1) },
    ambientColor: { value: new Vector3(...AMBIENT) },
    noiseMap: { value: this.noise },
    sceneDepth: { value: null as DepthTexture | null },
    hasSceneDepth: { value: false },
    depthRange: { value: new Vector2() },
  };
  private readonly puffMaterial = new ShaderMaterial({
    uniforms: this.lighting, vertexShader: PUFF_VERTEX, fragmentShader: PUFF_FRAGMENT,
    transparent: true, depthWrite: false, side: DoubleSide,
  });
  private readonly glowMaterial = glowMaterial({ noiseMap: this.lighting.noiseMap });
  private spriteAtlas: UtilitySpriteAtlas | null = null;
  private fireSequences: readonly FireSequence[] | undefined;
  private readonly fireSampler = { value: null as Texture | null };
  private readonly heSampler = { value: null as Texture | null };
  private readonly nativeFireMaterial = glowMaterial({ ...this.lighting, fireAtlas: this.fireSampler }, { FIRE_ATLAS: '' });
  private readonly nativeHeMaterial = glowMaterial({ ...this.lighting, heFlare: this.heSampler }, { HE_FLARE: '' });

  setUtilitySprites(atlas: UtilitySpriteAtlas | null): void {
    if (atlas === this.spriteAtlas) return;
    this.spriteAtlas = atlas;
    // The installed main emitter selects sequence IDs zero through two.
    const sequences = atlas?.sequences.filter(({ id }) => id <= 2);
    this.fireSequences = sequences?.length ? sequences : undefined;
    this.fireSampler.value?.dispose();
    this.heSampler.value?.dispose();
    this.fireSampler.value = atlas !== null && this.fireSequences !== undefined ? createTexture(atlas.texture, true, 'clamp') : null;
    this.heSampler.value = atlas === null ? null : createTexture(atlas.heFlare, true, 'clamp');
  }

  private readonly effects = new Map<string, EffectVisual>();
  private readonly flying = new Map<string, FlyingVisual>();
  private readonly volumes = new Map<string, SmokeVolume>();
  private smokeRise: SmokeRiseCache | undefined;
  private smokeMap: MapScene | null = null;
  private smokeBlast: SmokeBlastField | undefined;
  private readonly shadows = new SmokeSunShadows();
  get smokeShadows() { return this.shadows.uniforms; }
  private smokeNoise: Data3DTexture | undefined;
  private readonly view = new Frustum();
  private readonly viewProjection = new Matrix4();
  private readonly depthVolumeBounds = new Box3();
  private readonly axis = new Vector3();
  /** Where the puffs were last ordered from. */
  private readonly eye = new Vector3();

  constructor(
    private readonly grenade: GrenadeFactory,
    private readonly smokeProbes = mapActorProbeUniforms(),
  ) {}

  needsSceneDepth(camera: Camera): boolean {
    if (this.volumes.size === 0 && this.effects.size === 0) return false;
    camera.updateMatrixWorld();
    this.root.updateWorldMatrix(true, true);
    this.view.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
    for (const { puffs, glows } of this.effects.values()) {
      if ((glows.mesh.material === this.nativeFireMaterial || glows.mesh.material === this.nativeHeMaterial) && glows.mesh.visible && this.view.intersectsObject(glows.mesh)) return true;
      if (puffs.mesh.visible && this.view.intersectsObject(puffs.mesh)) return true;
    }
    for (const volume of this.volumes.values()) {
      const { mesh } = volume;
      if (mesh.visible && this.view.intersectsObject(mesh)
        && this.view.intersectsBox(volume.depthBounds(this.depthVolumeBounds))) return true;
    }
    return false;
  }

  setSceneDepth(texture: DepthTexture | null, near: number, far: number): void {
    this.lighting.sceneDepth.value = texture;
    this.lighting.hasSceneDepth.value = texture !== null;
    this.lighting.depthRange.value.set(near, far);
    for (const smoke of this.volumes.values()) smoke.setSceneDepth(texture, near, far);
  }

  /** The map's sun and tonemap light the smoke like the surfaces around it. */
  setLighting(lighting: MapLighting | null): void {
    this.shadows.setSun(lighting?.sunColor.some((channel) => channel > 0) ? lighting.sunDirection : null);
    if (lighting === null) {
      this.lighting.toneCurve.value.copy(NO_MAP_TONE.curve);
      this.lighting.toneRange.value.copy(NO_MAP_TONE.range);
      this.lighting.sunDirection.value.set(0, 1, 0);
      this.lighting.sunColor.value.set(1, 1, 1);
      return;
    }
    const curve = tonemapCurve(lighting.tonemap);
    this.lighting.toneCurve.value.set(curve.p, curve.q, curve.r, curve.s);
    this.lighting.toneRange.value.set(curve.u, curve.scale, curve.white, curve.gain);
    this.lighting.sunDirection.value.fromArray(sourcePoint(lighting.sunDirection));
    this.lighting.sunColor.value.fromArray(lighting.sunColor);
  }

  setSmokeMap(map: MapScene | null): void {
    this.smokeMap = map;
    this.smokeBlast = undefined;
  }

  /** Active projectiles of the interpolated frame at `tick`; anything else is removed. */
  update(
    projectiles: readonly ReplayProjectileRecord[], tick: number, tickRate: number,
    blasts: readonly SmokeBlast[] = [],
  ): void {
    const liveEffects = new Set<string>();
    const liveFlying = new Set<string>();
    const liveVolumes = new Set<string>();
    for (const projectile of projectiles) {
      if (!projectile.active) continue;
      if (projectile.phase === 'flying') {
        liveFlying.add(projectile.id);
        this.updateFlying(projectile, tick, tickRate);
      } else if (projectile.smoke_voxels !== undefined) {
        liveVolumes.add(projectile.id);
        let volume = this.volumes.get(projectile.id);
        if (volume === undefined) {
          const noise = this.smokeNoise ??= createSmokeNoise();
          volume = new SmokeVolume(this.lighting, this.smokeProbes, noise);
          this.volumes.set(projectile.id, volume);
          this.root.add(volume.mesh);
        }
        const { age, life } = ageOf(projectile, tick, tickRate);
        volume.mesh.position.fromArray(sourcePoint(projectile.position));
        const { density } = smokeEnvelope(age, life);
        const growth = smoothstep(SMOKE_VOLUME_ONSET_SECONDS, SMOKE_GROW_SECONDS, age);
        const progress = (age - SMOKE_VOLUME_ONSET_SECONDS) / (SMOKE_GROW_SECONDS - SMOKE_VOLUME_ONSET_SECONDS);
        const weights = growth > 0 && progress < 1 ? smokeRiseWeights[Math.floor(progress * SMOKE_RISE_PHASES)] : undefined;
        const opacity = weights === undefined ? growth : Math.min(1, growth * SMOKE_RISE_OPACITY_GAIN);
        const source = projectile.smoke_voxels;
        const disturbed = blasts.length === 0 ? source : (this.smokeBlast ??= new SmokeBlastField(this.smokeMap))
          .runs(projectile.id, source, projectile.position, projectile.start_tick, blasts, tick, tickRate);
        const runs = weights === undefined ? disturbed
          : (this.smokeRise ??= new SmokeRiseCache()).runs(disturbed, weights);
        volume.set(runs, opacity * density, age, projectile.smoke_color);
      } else {
        liveEffects.add(projectile.id);
        const cover = projectile.kind === 'he' || projectile.kind === 'he_event'
          ? blastSmokeCover(projectile, projectiles, tickRate) : 0;
        this.updateEffect(projectile, tick, tickRate, cover);
      }
    }
    for (const [id, volume] of this.volumes) if (!liveVolumes.has(id)) { volume.dispose(); this.volumes.delete(id); }
    for (const [id, visual] of this.flying) if (!liveFlying.has(id)) { visual.object.removeFromParent(); this.flying.delete(id); }
    for (const [id, visual] of this.effects) if (!liveEffects.has(id)) { this.removeEffect(visual); this.effects.delete(id); }
    this.shadows.update(this.volumes);
  }

  /** What the factory draws has changed: grenades in flight are made again at the next update. */
  remakeGrenades(): void {
    for (const visual of this.flying.values()) visual.object.removeFromParent();
    this.flying.clear();
  }

  private updateFlying(projectile: ReplayProjectileRecord, tick: number, tickRate: number): void {
    let visual = this.flying.get(projectile.id);
    if (visual === undefined) {
      const object = this.grenade(projectile);
      visual = { object, scale: object.scale.clone() };
      this.flying.set(projectile.id, visual);
      this.root.add(visual.object);
    }
    const spin = grenadeSpin(projectile, tick, tickRate);
    visual.object.position.fromArray(sourcePoint(projectile.position));
    visual.object.quaternion.setFromAxisAngle(this.axis.fromArray(sourcePoint(spin.axis)), spin.angle);
  }

  private updateEffect(projectile: ReplayProjectileRecord, tick: number, tickRate: number, smokeCover: number): void {
    let visual = this.effects.get(projectile.id);
    if (visual === undefined) {
      const puffs = new InstanceLayer<Puff>(this.puffMaterial, [['puffCentre', 3], ['puffShape', 4], ['puffMotion', 4], ['puffTint', 3]], (puff, [at, shape, motion, tint], index, centre) => {
        const reach = relative(puff.position, centre, at!, index * 3);
        shape!.set([puff.size, puff.alpha, puff.shade, puff.disc ? 1 : 0], index * 4);
        tint!.set(puff.tint ?? WHITE_TINT, index * 3);
        // The shader compares world heights: Source Z is world Y.
        motion!.set([puff.seed, puff.spin, puff.thin, puff.ground === -Infinity ? -1e6 : puff.ground], index * 4);
        return reach + puff.size;
      });
      const fields: [string, number][] = [['glowCentre', 3], ['glowShape', 4], ['glowMotion', 3], ['glowColor', 3]];
      if (utilityLook(projectile.kind) === 'fire') fields.push(['fireCropped', 4], ['fireUncropped', 4]);
      const glows = new InstanceLayer<Glow>(this.glowMaterial, fields, (glow, [at, shape, motion, color, cropped, uncropped], index, centre) => {
        if (glow.fireFrame !== undefined) {
          cropped!.set(glow.fireFrame.cropped, index * 4);
          uncropped!.set(glow.fireFrame.uncropped, index * 4);
        }
        const reach = relative(glow.position, centre, at!, index * 3);
        shape!.set([glow.width, glow.height, GLOW_KIND[glow.kind], glow.intensity], index * 4);
        motion!.set([glow.seed, glow.time, glow.cover], index * 3);
        color!.set(glow.color, index * 3);
        return reach + glow.width + glow.height + SPRITE_PULL;
      });
      const group = new Group();
      group.add(puffs.mesh, glows.mesh);
      visual = { group, puffs, glows, shown: { puffs: [], centre: projectile.position } };
      this.effects.set(projectile.id, visual);
      this.root.add(group);
    }
    visual.group.position.fromArray(sourcePoint(projectile.position));
    const look = utilityLook(projectile.kind);
    const nativeFire = this.fireSequences !== undefined && look === 'fire';
    const nativeHe = this.spriteAtlas !== null && look === 'he';
    const { puffs, glows } = effectParts(projectile, tick, tickRate, smokeCover, this.fireSequences, nativeHe);
    const showFlare = nativeHe && glows.some(({ kind }) => kind === 'heFlare');
    visual.glows.mesh.material = nativeFire ? this.nativeFireMaterial : showFlare ? this.nativeHeMaterial : this.glowMaterial;
    visual.shown = { puffs, centre: projectile.position };
    visual.puffs.set(farToNear(puffs, this.eye), projectile.position);
    visual.glows.set(glows, projectile.position);
  }

  /**
   * Blended puffs draw far to near from the camera about to render. Glows add
   * light and need no order. Only a moved camera rewrites the puffs.
   */
  prepare(camera: Camera, overview = false): void {
    for (const { object, scale } of this.flying.values()) {
      const size = overview ? Math.max(1, Math.min(5, object.position.distanceTo(camera.position) / 250)) : 1;
      object.scale.copy(scale).multiplyScalar(size);
    }
    if (this.eye.equals(camera.position)) return;
    this.eye.copy(camera.position);
    for (const visual of this.effects.values()) visual.puffs.set(farToNear(visual.shown.puffs, this.eye), visual.shown.centre);
  }

  private removeEffect(visual: EffectVisual): void {
    visual.group.removeFromParent();
    visual.puffs.dispose();
    visual.glows.dispose();
  }

  dispose(): void {
    for (const visual of this.effects.values()) this.removeEffect(visual);
    this.remakeGrenades();
    this.effects.clear();
    for (const volume of this.volumes.values()) volume.dispose();
    this.volumes.clear();
    this.smokeRise = undefined;
    this.setSmokeMap(null);
    this.smokeNoise?.dispose();
    this.shadows.dispose();
    this.setUtilitySprites(null);
    this.nativeHeMaterial.dispose();
    this.nativeFireMaterial.dispose();
    this.puffMaterial.dispose(); this.glowMaterial.dispose(); this.noise.dispose();
  }
}
