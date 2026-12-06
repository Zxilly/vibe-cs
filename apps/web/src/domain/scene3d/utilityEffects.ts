/**
 * Utility in the 3D replay: grenades in flight and the effects they leave.
 * Every picture is a pure function of the projectile record and the tick, so
 * scrubbing to a tick twice draws the same frame and a paused replay holds
 * still. Layouts are in Source units (Z up); the effect objects convert.
 *
 * Legacy unjournaled smoke uses lit puffs. Fire, explosion cards, flashes and
 * sparks use premultiplied glows. Both are instanced quads that
 * face the camera in their vertex shader, so orbiting a paused replay needs no
 * update here. Puffs soften against the opaque scene depth.
 */
import {
  Box3, Data3DTexture, DataTexture, FloatType, Frustum, Group, InstancedBufferAttribute, InstancedBufferGeometry,
  type Camera, type DepthTexture, type Texture, LinearFilter, LinearMipmapLinearFilter, MathUtils, Matrix4, Mesh,
  NearestFilter, type Object3D, PlaneGeometry, RedFormat, RepeatWrapping, RGBAFormat, Scene, Sphere, UnsignedByteType,
  Vector2, Vector3, Vector4,
} from 'three';
import { texture, uniform } from 'three/tsl';
import type { NodeMaterial, TextureNode } from 'three/webgpu';

import type { MapLightProbe, MapLighting, MapScene } from '../../data/mapSceneBinary';
import type { ParticleProfile, ParticleProfiles, UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayBulletTrace, ReplayFrameRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { FireBloomSmoke } from './fireBloomSmoke';
import { fireFrameAt, fireMovement, fireStepDamping } from './fireSheetAnimation';
import { GroundFireField } from './groundFireField';
import { molotovSiteBirths } from './groundFireLayout';
import { GroundFireSurface } from './groundFireSurface';
import { fireGlows, type FireSheets, groundFireSheets } from './groundFireSprites';
import { incendiaryHeading } from './incendiaryFlames';
import { createDirectionalActorProbeUniforms, setActorLightProbeVolume } from './mapActorProbes';
import { effectLighting } from './mapAmbientEffects';
import { tonemapCurve } from './mapSceneMath';
import { createTexture } from './mapSceneTextures';
import { createGlowMaterial, createPuffMaterial, SPRITE_PULL, UTILITY_GLOW_CODE, type UtilityLightingUniforms } from './utilityEffectShaders';
import { type Point3, sourcePoint } from './sceneMath';
import { SmokeBlastField, type SmokeBlast } from './smokeBlast';
import { opticalSmokeDensity, sampleSmokeField, type SmokeFieldFrame, type SmokeFieldSample } from './smokeField';
import { SMOKE_CELL, SMOKE_EDGE, SmokeRiseCache, smokeVoxelDensity, type SmokeVoxelRuns } from './smokeGrid';
import { SmokeSunShadows } from './smokeSunShadows';
import { SmokeVolume, smokeTint } from './smokeVolume';
import { SmokeNoiseTextures } from './smokeNoiseTexture';
import { UTILITY_LOOK, utilityLook } from './utilityLook';
import { projectedScorchByScene } from './worldDecals';
import { ageOf, clamp01, easeOut, generator, type Glow, GOLDEN_ANGLE,
  particleCurve, particleGrowth, particleLinearColor, particleRange, seedOf, smoothstep, TAU } from './utilityParticles';

const { lerp } = MathUtils;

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

const UTILITY_SMOKE_CONFIG = {
  growSeconds: 1,
  /** The recorded occupied grid appears before the visible smoke begins expanding. */
  volumeOnsetSeconds: 0.5,
  risePhases: 32,
  riseOpacityGain: 1.8,
  /** The Mirage network journals enter their terminal phase about three seconds before expiry. */
  fadeSeconds: 3,
  puffCount: 30,
  /** Light grey; the map's light and tonemap make the final colour. */
  albedo: 0.6,
  defaultRadius: 144,
  goldenStep: 0.618_034,
} as const;

export const SMOKE_GROW_SECONDS = UTILITY_SMOKE_CONFIG.growSeconds;
const SMOKE_VOLUME_ONSET_SECONDS = UTILITY_SMOKE_CONFIG.volumeOnsetSeconds;
const SMOKE_RISE_PHASES = UTILITY_SMOKE_CONFIG.risePhases;
const SMOKE_RISE_OPACITY_GAIN = UTILITY_SMOKE_CONFIG.riseOpacityGain;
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
export const SMOKE_FADE_SECONDS = UTILITY_SMOKE_CONFIG.fadeSeconds;
const SMOKE_PUFFS = UTILITY_SMOKE_CONFIG.puffCount;
const SMOKE_ALBEDO = UTILITY_SMOKE_CONFIG.albedo;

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
  const radius = record.radius ?? UTILITY_SMOKE_CONFIG.defaultRadius;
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
      seed: (seed + index * UTILITY_SMOKE_CONFIG.goldenStep) % 1,
      spin: slot.phase[0] + age * 0.06 * (index % 2 === 0 ? 1 : -1),
      thin: 1 - density,
      ground,
      disc: false,
    };
  });
}

/* ── glows ────────────────────────────────────────────────────────────── */

const UTILITY_GLOW_CONFIG = {
  flash: {
    color: [0.78, 0.88, 1] as Point3,
    defaultDurationSeconds: 0.25,
    defaultRenderTint: [226, 244, 255] as const,
    defaultRadius: 256,
  },
  decoy: {
    sparkColor: [1, 0.82, 0.5] as Point3,
    slotSeconds: 0.45,
    popSeconds: 0.16,
    seedStep: 0.754_877,
    popProbability: 0.6,
    sparkCount: 5,
    liftZ: 6,
  },
  he: {
    /** [254,158,94] sRGB */
    flareTint: [0.991102, 0.341914, 0.111932] as Point3,
    /** [255,188,154] sRGB */
    lensTint: [1, 0.502886, 0.323143] as Point3,
    defaultLensLifeSeconds: 0.1,
    defaultLensFadeStart: 0.75,
    defaultLensRadius: 1000,
    defaultLensAlpha: 0.75,
    lensLiftZ: 10,
    defaultFlareDurationSeconds: 0.25,
    defaultBriefFlareDurationSeconds: 0.1875,
    defaultFlareScale: 6,
    smokeCoverRange: [0.1, 0.7] as const,
    fadeMaxStartSeconds: 0.27,
    fadeLifeFraction: 0.8,
    coreBirths: [0, 0.05, 0.1] as const,
    groundCardCount: 3,
  },
} as const;

const UTILITY_EFFECTS_CONFIG = {
  noiseEdge: 256,
  minInstanceCapacity: 8,
  noGroundSentinel: -1e6,
  /** Ambient light of the puffs, linear; tuned against the maps' sun and tonemap. */
  ambientColor: [0.6, 0.61, 0.64] as Point3,
  defaultDepthRange: [1, 1000] as const,
  defaultMolotovRadiance: [6, 4, 3, 4] as const,
  grenadeSpinRateHz: 1.6,
  overviewScaleDistance: 250,
  overviewMaxScale: 5,
  flyingPhase: 'flying',
  incendiaryKind: 'incendiary',
  heKinds: new Set<string>(['he', 'he_event']),
} as const;

const WHITE_TINT = smokeTint(undefined);

function heLens(record: ReplayProjectileRecord, age: number, exposed: number, profile?: ParticleProfile): Glow | null {
  const he = UTILITY_GLOW_CONFIG.he;
  const life = profile?.life?.[0] ?? he.defaultLensLifeSeconds;
  const brief = (1 - exposed) * 1.15 * (1 - smoothstep(life * (profile?.fadeOut?.[0] ?? he.defaultLensFadeStart), life, age));
  const flash = exposed * 2 * (1 - smoothstep(0.032, 0.067, age));
  const ignition = smoothstep(0.038, 0.076, age);
  const glow = exposed * 0.25 * ignition * (1 - smoothstep(0.16, 0.22, age));
  if (brief + flash + glow <= 0) return null;
  const [x, y, z] = record.position;
  const white = brief + flash;
  const scatter = 0.04 * smoothstep(0.085, 0.145, age);
  const earlyGlow = 1 - smoothstep(0.083, 0.122, age);
  const spread = 0.25 * ignition * (1 - smoothstep(0.085, 0.13, age));
  const radius = profile?.radius?.[0] ?? he.defaultLensRadius;
  const width = 0.8 * radius * lerp(1, 2.45, exposed);
  const height = 0.48 * radius * lerp(2.3, 1.68 + spread, exposed);
  const tint = profile?.color ? particleLinearColor(profile.color[0]) : he.lensTint;
  return {
    position: [x, y, z + he.lensLiftZ], width, height, kind: 'heLens',
    intensity: profile?.alpha?.[0] ?? he.defaultLensAlpha, seed: exposed, time: age, cover: 0,
    color: [tint[0] * white + glow, tint[1] * white + (0.18 + scatter - 0.025 * earlyGlow) * glow,
      tint[2] * white + (0.014 + scatter - 0.005 * earlyGlow) * glow],
  };
}

function heFlare(record: ReplayProjectileRecord, age: number, smokeCover: number, exposed: number, profiles?: ParticleProfiles): Glow | null {
  const he = UTILITY_GLOW_CONFIG.he;
  const clear = profiles?.heFlare, brief = profiles?.heBriefFlare;
  const duration = lerp(clear?.life?.[0] ?? he.defaultFlareDurationSeconds, brief?.life?.[0] ?? he.defaultBriefFlareDurationSeconds, smokeCover);
  if (age >= duration) return null;
  const t = age / duration;
  const random = generator(seedOf(record.id));
  const angle = random() * TAU;
  const radius = particleRange(clear?.radius ?? [2, 3], random());
  const growth = particleGrowth(clear?.growth ?? [10, 15, 0.55], t);
  const fadeStart = 1 - lerp(clear?.fadeOut?.[0] ?? 0.5, brief?.fadeOut?.[0] ?? 1, smokeCover);
  const flash = 1 - 0.95 * exposed * smoothstep(0.034, 0.085, age);
  const afterglow = 0.24 * exposed * smoothstep(0.09, 0.14, age);
  const flashGain = 1 + 0.15 * exposed * (1 - smoothstep(0.035, 0.08, age));
  const tint = clear?.color ? particleLinearColor(clear.color[0]) : he.flareTint;
  const scale = clear?.radiusScale ?? he.defaultFlareScale;
  return {
    position: record.position, width: radius * growth * scale * (1 - 0.5 * smoothstep(0.02, 0.15, age)), height: 0,
    kind: 'heFlare', intensity: (flash + afterglow) * (1 - clamp01((t - fadeStart) / (1 - fadeStart))), seed: angle, time: age,
    cover: 1, color: [tint[0] * flashGain, tint[1] * flashGain, tint[2] * flashGain],
  };
}

/** The visible fireball is shorter and more compact when the blast starts inside smoke. */
export function explosionGlows(
  record: ReplayProjectileRecord, tick: number, tickRate: number, smokeCover = 0, atlas?: UtilitySpriteAtlas,
): readonly Glow[] {
  if (atlas === undefined || tick < record.start_tick || tick >= record.end_tick) return [];
  const he = UTILITY_GLOW_CONFIG.he;
  const { age, life } = ageOf(record, tick, tickRate);
  const fade = 1 - smoothstep(Math.min(he.fadeMaxStartSeconds, life * he.fadeLifeFraction), life, age);
  const exposed = 1 - smoothstep(he.smokeCoverRange[0], he.smokeCoverRange[1], smokeCover);
  const glows = heFireball(record, age, smokeCover, exposed, fade, atlas);
  const flash = heFlare(record, age, smokeCover, exposed, atlas.particles);
  if (flash !== null) glows.push(flash);
  const lens = heLens(record, age, exposed, atlas.particles?.heLens);
  if (lens !== null) glows.push(lens);
  return glows;
}

function heFireball(record: ReplayProjectileRecord, age: number, cover: number, exposed: number, fade: number, atlas: UtilitySpriteAtlas): Glow[] {
  const he = UTILITY_GLOW_CONFIG.he;
  const glows: Glow[] = [];
  const random = generator(seedOf(record.id + ':fireball'));
  const [x, y, z] = record.position;
  const ringStart = random() * TAU;
  const rise = exposed * smoothstep(0.16, 0.245, age);
  const sheetRate = 1 + 0.8 * exposed + 1.15 * rise;
  const coreBirths = atlas.particles?.heCore.birthTimes ?? he.coreBirths;
  for (let index = 0; index < coreBirths.length + he.groundCardCount; index += 1) {
    const ground = index >= coreBirths.length;
    const profile = ground ? atlas.particles?.heGround : atlas.particles?.heCore;
    const delay = ground ? 0 : coreBirths[index]! * (1 - 0.12 * exposed);
    const elapsed = age - delay;
    const life = lerp(1, 0.5, cover) * particleRange(profile?.life ?? (ground ? [1.5, 6] : [1, 2]), random());
    const radius = particleRange(profile?.radius ?? (ground ? [75, 125] : [90, 180]), random()) * (ground ? lerp(1, 0.8, cover) : 1);
    const spin = TAU * random();
    const direction = ground ? ringStart + (index - coreBirths.length) * TAU / he.groundCardCount : TAU * random();
    const speed = ground ? particleRange(profile?.speed ?? [25, 200], random()) : 20;
    const sequence = random();
    if (elapsed < 0 || elapsed >= life || (delay > 0 && cover >= 0.5)) continue;
    const u = elapsed / life;
    // An exposed lobe forms at a larger radius and rises and spreads faster.
    const [initial, final, bias] = profile?.growth ?? [0.333, 1, 1 / 1.23];
    const size = particleGrowth([initial + 0.10 * exposed, final, bias], u);
    const drag = profile?.drag ?? 0;
    const damping = fireStepDamping(1 - drag);
    const acceleration = profile?.gravity?.[2] ?? 0;
    const advect = drag > 0 ? fireMovement(elapsed, speed, 0, damping) : speed * elapsed;
    const lift = drag > 0 && acceleration !== 0 ? fireMovement(elapsed, 0, acceleration, damping) : 0;
    const travel = ground ? 20 + advect * (1 + 0.45 * exposed) : advect;
    const [fadeStart, fadeEnd] = profile?.fadeOut ?? (ground ? [0.75, 1] : [0.5, 0.75]);
    const frame = (sheet: UtilitySpriteAtlas['heFireballHeat'], rate = 1) =>
      fireFrameAt(sheet.sequences[Math.floor(sequence * sheet.sequences.length)]!, clamp01(u * rate * sheetRate));
    glows.push({
      kind: 'heFireball', position: [x + Math.cos(direction) * travel, y + Math.sin(direction) * travel,
        z + (ground ? 8 : 18 - 8 * exposed + 14 * rise + (25 + 25 * exposed) * elapsed + lift)],
      width: radius * size * (ground ? 1.45 : 1), height: 0, color: [1, 1, 1], seed: spin + 3 * elapsed, time: age,
      intensity: (1 - 0.1 * exposed) * fade * (ground ? 0.84 : 1) * (1 - smoothstep(fadeStart, fadeEnd, u)),
      cover: 0,
      heFrames: { exposed, heat: frame(atlas.heFireballHeat), smoke: frame(atlas.heFireballSmoke),
        ...(ground ? {} : { flame: frame(atlas.heFireballFlame, 2) }) },
    });
  }
  return glows;
}

/** The instantaneous flashbang sprite uses the VPCF radius and lifetime. */
export function flashGlows(
  record: ReplayProjectileRecord, tick: number, tickRate: number,
  profile?: Pick<ParticleProfile, 'life' | 'radius' | 'alpha' | 'renderTint' | 'fadeOut'>,
): readonly Glow[] {
  const fl = UTILITY_GLOW_CONFIG.flash;
  const { age } = ageOf(record, tick, tickRate);
  const duration = profile?.life?.[0] ?? fl.defaultDurationSeconds;
  if (age >= duration) return [];
  const [r, g, b] = profile?.renderTint ?? fl.defaultRenderTint;
  const [refR, refG, refB] = fl.defaultRenderTint;
  const tint: Point3 = [fl.color[0] * (r / refR), fl.color[1] * (g / refG), fl.color[2] * (b / refB)];
  const fade = profile?.fadeOut?.[0] ?? 1;
  const strength = (profile?.alpha?.[0] ?? 1) * (fade > 0 ? clamp01((1 - age / duration) / fade) : 1);
  return [{ position: record.position, width: profile?.radius?.[0] ?? fl.defaultRadius, height: 0,
    kind: 'sprite', intensity: strength, seed: seedOf(record.id), time: age, cover: 0, color: tint }];
}

/** Decoy: a pop of sparks at irregular, seeded moments, like the gunfire it fakes. */
export function decoyGlows(record: ReplayProjectileRecord, tick: number, tickRate: number): readonly Glow[] {
  const dc = UTILITY_GLOW_CONFIG.decoy;
  const { age } = ageOf(record, tick, tickRate);
  const seed = seedOf(record.id);
  const slot = Math.floor(age / dc.slotSeconds);
  const glows: Glow[] = [];
  for (const index of [slot - 1, slot]) {
    if (index < 0) continue;
    const random = generator((seed + index * dc.seedStep) % 1);
    if (random() > dc.popProbability) continue;
    const since = age - (index * dc.slotSeconds + random() * (dc.slotSeconds - dc.popSeconds));
    if (since < 0 || since > dc.popSeconds) continue;
    const t = since / dc.popSeconds;
    const [x, y, z] = record.position;
    glows.push({
      position: [x, y, z + dc.liftZ], width: 22 * (1 - t * 0.5), height: 0, kind: 'sprite',
      intensity: 1.4 * (1 - t), seed, time: age, cover: 0.2, color: dc.sparkColor,
    });
    for (let spark = 0; spark < dc.sparkCount; spark += 1) {
      const angle = random() * TAU;
      const rise = random();
      const travel = 18 + 26 * random();
      glows.push({
        position: [x + Math.cos(angle) * travel * t, y + Math.sin(angle) * travel * t, z + dc.liftZ + (rise * 30 - 40 * t) * t],
        width: 5 + 4 * (1 - t), height: 0, kind: 'sprite', intensity: 1.2 * (1 - t), seed, time: age, cover: 0.3, color: dc.sparkColor,
      });
    }
  }
  return glows;
}

/** The pictures of one effect record at a tick. */
export function effectParts(
  record: ReplayProjectileRecord, tick: number, tickRate: number, smokeCover = 0, fireSheets?: FireSheets, heAtlas?: UtilitySpriteAtlas,
  siteBirths?: ReadonlyMap<string, number>, ignitionHeading?: number,
): { readonly puffs: readonly Puff[]; readonly glows: readonly Glow[] } {
  switch (utilityLook(record.kind)) {
    case UTILITY_LOOK.smoke: return { puffs: record.smoke_field === undefined ? smokePuffs(record, tick, tickRate) : [], glows: [] };
    case UTILITY_LOOK.fire: return { puffs: [], glows: fireGlows(record, tick, tickRate, fireSheets, siteBirths, ignitionHeading) };
    case UTILITY_LOOK.he: return { puffs: [], glows: explosionGlows(record, tick, tickRate, smokeCover, heAtlas) };
    case UTILITY_LOOK.flash: return { puffs: [], glows: flashGlows(record, tick, tickRate, heAtlas?.particles?.flash) };
    case UTILITY_LOOK.decoy: return { puffs: [], glows: decoyGlows(record, tick, tickRate) };
    case null: return { puffs: [], glows: [] };
  }
}

function transformSmokeField(sample: SmokeFieldSample, transform: (runs: SmokeVoxelRuns) => SmokeVoxelRuns): SmokeFieldSample {
  const apply = (frame: SmokeFieldFrame): SmokeFieldFrame => {
    const core = transform(frame.core);
    const expanded = frame.expanded === frame.core ? core : transform(frame.expanded);
    return core === frame.core && expanded === frame.expanded ? frame : { core, expanded };
  };
  const previous = apply(sample.previous);
  const current = sample.current === sample.previous ? previous : apply(sample.current);
  return { ...sample, previous, current };
}

function blastSmokeCover(
  blast: ReplayProjectileRecord, projectiles: readonly ReplayProjectileRecord[], tickRate: number,
): number {
  let cover = 0;
  for (const smoke of projectiles) {
    if (!smoke.active || smoke.smoke_field === undefined
      || smoke.start_tick > blast.start_tick || smoke.end_tick < blast.start_tick) continue;
    const { age, life } = ageOf(smoke, blast.start_tick, tickRate);
    const growth = smoothstep(SMOKE_VOLUME_ONSET_SECONDS, SMOKE_GROW_SECONDS, age);
    const density = smokeEnvelope(age, life).density;
    const field = sampleSmokeField(smoke.smoke_field, blast.start_tick, tickRate);
    const start = smokeVoxelDensity(field.previous.core, smoke.position, blast.position);
    const end = smokeVoxelDensity(field.current.core, smoke.position, blast.position);
    const covered = opticalSmokeDensity(lerp(start, end, field.blend)) * growth * density;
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
  return {
    axis: [Math.cos(theta) * flat, Math.sin(theta) * flat, lean],
    angle: ((tick - record.start_tick) / tickRate) * TAU * UTILITY_EFFECTS_CONFIG.grenadeSpinRateHz,
  };
}

/* ── GPU objects ──────────────────────────────────────────────────────── */

/**
 * The object drawn for a grenade in flight, centred on its origin. The module places and turns it, and calls the
 * factory once per grenade until `remakeGrenades`.
 */
export type GrenadeFactory = (projectile: ReplayProjectileRecord) => Object3D;

const EFFECT_NOISE_EDGE = UTILITY_EFFECTS_CONFIG.noiseEdge;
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
  readonly mesh: Mesh<InstancedBufferGeometry, NodeMaterial>;
  private arrays: Float32Array[] = [];
  private capacity = 0;

  constructor(
    material: NodeMaterial,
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
      this.capacity = Math.max(UTILITY_EFFECTS_CONFIG.minInstanceCapacity, 2 ** Math.ceil(Math.log2(items.length)));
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
  readonly smoke: boolean;
  field?: GroundFireField;
  bloom?: Mesh<InstancedBufferGeometry, NodeMaterial>;
  incendiary?: Glow[];
  he?: Glow[];
  /** This tick's puffs and the record position they are written around. */
  shown: { readonly puffs: readonly Puff[]; readonly centre: Point3 };
}

interface FlyingVisual { readonly object: Object3D; readonly scale: Vector3 }

/** Puffs ordered by distance from a world (Three) point, farthest first. */
function farToNear(puffs: readonly Puff[], eye: Vector3): readonly Puff[] {
  const distance = ({ position: [x, y, z] }: Puff) => (x - eye.x) ** 2 + (z - eye.y) ** 2 + (-y - eye.z) ** 2;
  return puffs.map((puff) => ({ puff, away: distance(puff) })).toSorted((a, b) => b.away - a.away).map(({ puff }) => puff);
}

/** Source positions are Z-up. The same order feeds both fire targets. */
function sortIncendiary(glows: Glow[], forward: Vector3): Glow[] {
  // oxlint-disable-next-line unicorn/no-array-sort -- callers pass a copy or the effect's own stored order, which is re-sorted in place on camera turns
  return glows.sort((a, b) => {
    const discOrder = Number(b.kind === 'ground') - Number(a.kind === 'ground');
    if (discOrder) return discOrder;
    const [ax, ay, az] = a.position, [bx, by, bz] = b.position;
    return (bx - ax) * forward.x + (bz - az) * forward.y - (by - ay) * forward.z;
  });
}

function sortHe(glows: Glow[], forward: Vector3): Glow[] {
  // oxlint-disable-next-line unicorn/no-array-sort -- prepare() reorders the stored he glows in place on camera turns
  return glows.sort((a, b) => {
    const layer = Number(b.kind === 'heFireball') - Number(a.kind === 'heFireball');
    if (layer) return layer;
    const [ax, ay, az] = a.position, [bx, by, bz] = b.position;
    return (bx - ax) * forward.x + (bz - az) * forward.y - (by - ay) * forward.z;
  });
}

function heCameraGlows(glows: readonly Glow[], profile: ParticleProfile | undefined, eye: Vector3, centre: Point3): readonly Glow[] {
  const alpha = profile?.distanceAlpha;
  if (alpha == null) return glows;
  const [x, y, z] = sourcePoint(centre);
  const distance = Math.hypot(x - eye.x, y - eye.y, z - eye.z);
  const t = clamp01((distance - alpha.input[0]) / (alpha.input[1] - alpha.input[0]));
  const weight = clamp01(particleCurve(alpha.curve, particleRange(alpha.output, t)));
  return glows.map((glow) => glow.kind === 'heLens' ? { ...glow, intensity: glow.intensity * weight } : glow);
}

/** World offset of a Source point from the effect's centre, Three axes. */
function relative(point: Point3, centre: Point3, out: Float32Array, at: number): number {
  const [x, y, z] = sourcePoint([point[0] - centre[0], point[1] - centre[1], point[2] - centre[2]]);
  out[at] = x; out[at + 1] = y; out[at + 2] = z;
  return Math.hypot(x, y, z);
}

/** Without a map: a neutral sun and an identity tonemap, x (0 x + 1) / (x (0 x + 0) + 1). */
const NO_MAP_TONE = { curve: new Vector4(0, 1, 0, 0), range: new Vector4(1, 1, 16, 1) };

function createPlaceholderDepth(): DataTexture {
  const tex = new DataTexture(new Float32Array([1]), 1, 1, RedFormat, FloatType);
  tex.minFilter = tex.magFilter = NearestFilter;
  tex.needsUpdate = true;
  return tex;
}

function createPlaceholderSprite(): DataTexture {
  const tex = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.needsUpdate = true;
  return tex;
}

interface TextureSlot {
  readonly node: TextureNode;
  current: Texture | null;
}

export class UtilityEffects {
  readonly root = new Group();
  /** Geometry authored solely for the effects bloom pass, never added to the main scene. */
  readonly bloomScene = new Scene();
  private readonly bloomSmoke = new FireBloomSmoke();
  private readonly noise = noiseTexture();
  private readonly placeholderDepth = createPlaceholderDepth();
  private readonly placeholderSprite = createPlaceholderSprite();
  private readonly sceneDepthBox = { value: null as DepthTexture | null };

  private readonly lighting: UtilityLightingUniforms = {
    mapOutputLinear: uniform(0),
    toneCurve: uniform(NO_MAP_TONE.curve.clone()),
    toneRange: uniform(NO_MAP_TONE.range.clone()),
    sunDirection: uniform(new Vector3(0, 1, 0)),
    sunColor: uniform(new Vector3(1, 1, 1)),
    ambientColor: uniform(new Vector3(...UTILITY_EFFECTS_CONFIG.ambientColor)),
    noiseMap: texture(this.noise),
    sceneDepth: texture(this.placeholderDepth),
    hasSceneDepth: uniform(0),
    depthRange: uniform(new Vector2(...UTILITY_EFFECTS_CONFIG.defaultDepthRange)),
  };

  private readonly linearOutputFlag = {
    get value(): boolean { return this.owner.lighting.mapOutputLinear.value > 0.5; },
    set value(enabled: boolean) { this.owner.lighting.mapOutputLinear.value = enabled ? 1 : 0; },
    owner: this,
  };

  private readonly smokeLightAdapter = {
    mapOutputLinear: this.linearOutputFlag,
    toneCurve: this.lighting.toneCurve,
    toneRange: this.lighting.toneRange,
    sunDirection: this.lighting.sunDirection,
    sunColor: this.lighting.sunColor,
  };

  private makeSlot(): TextureSlot {
    return { node: texture(this.placeholderSprite), current: null };
  }

  private setSlot(slot: TextureSlot, next: Texture | null): void {
    slot.current?.dispose();
    slot.current = next;
    slot.node.value = next ?? this.placeholderSprite;
  }

  private readonly puffMaterial = createPuffMaterial(this.lighting);
  private readonly glowMaterial = createGlowMaterial({ lighting: this.lighting });
  private readonly flashSlot = this.makeSlot();
  private readonly flashMaterial = createGlowMaterial({
    lighting: this.lighting,
    flashSprite: true,
    flashMap: this.flashSlot.node,
  });

  private spriteAtlas: UtilitySpriteAtlas | null = null;
  private fireSheets: (FireSheets & Pick<UtilitySpriteAtlas, 'particles'>) | undefined;
  private replayFrames: readonly ReplayFrameRecord[] = [];
  private readonly molotovBirths = new Map<string, ReadonlyMap<string, number>>();
  private readonly effectProbes = createDirectionalActorProbeUniforms();
  private readonly placeholderActorProbes = this.effectProbes.actorProbes.value;
  private actorProbeTexture: Data3DTexture | null = null;
  private readonly incendiaryHeadings = new Map<string, number>();

  private readonly molotovCenterSlot = this.makeSlot();
  private readonly molotovOutlineSlot = this.makeSlot();
  private readonly incendiaryOutlineSlot = this.makeSlot();
  private readonly incendiaryGasSlot = this.makeSlot();
  private readonly ignitionBurstSlot = this.makeSlot();
  private readonly fireSlot = this.makeSlot();
  private readonly heSlot = this.makeSlot();
  private readonly heLensSlot = this.makeSlot();
  private readonly heHeatSlot = this.makeSlot();
  private readonly heFlameSlot = this.makeSlot();
  private readonly heSmokeSlot = this.makeSlot();
  private readonly molotovRadiance = uniform(new Vector4(...UTILITY_EFFECTS_CONFIG.defaultMolotovRadiance));

  private readonly nativeFireMaterial = createGlowMaterial({
    lighting: this.lighting,
    fireAtlas: true,
    fireTex: this.fireSlot.node,
    centerTex: this.molotovCenterSlot.node,
    outlineTex: this.molotovOutlineSlot.node,
    gasTex: this.incendiaryGasSlot.node,
    molotovRadiance: this.molotovRadiance,
  });
  private readonly nativeIncendiaryMaterial = createGlowMaterial({
    lighting: this.lighting,
    fireAtlas: true,
    incendiaryFire: true,
    fireTex: this.incendiaryGasSlot.node,
    centerTex: this.incendiaryOutlineSlot.node,
    outlineTex: this.incendiaryOutlineSlot.node,
    ignitionTex: this.ignitionBurstSlot.node,
  });
  private readonly fireBloomMaterial = createGlowMaterial({
    lighting: this.lighting,
    fireAtlas: true,
    effectsBloom: true,
    bloomSmoke: this.bloomSmoke.uniforms,
    fireTex: this.fireSlot.node,
    centerTex: this.molotovCenterSlot.node,
    outlineTex: this.molotovOutlineSlot.node,
    gasTex: this.incendiaryGasSlot.node,
    molotovRadiance: this.molotovRadiance,
  });
  private readonly incendiaryBloomMaterial = createGlowMaterial({
    lighting: this.lighting,
    fireAtlas: true,
    incendiaryFire: true,
    effectsBloom: true,
    bloomSmoke: this.bloomSmoke.uniforms,
    fireTex: this.incendiaryGasSlot.node,
    centerTex: this.incendiaryOutlineSlot.node,
    outlineTex: this.incendiaryOutlineSlot.node,
    ignitionTex: this.ignitionBurstSlot.node,
  });
  private readonly nativeHeMaterial = createGlowMaterial({
    lighting: this.lighting,
    heFlare: true,
    heFlareTex: this.heSlot.node,
    heLensTex: this.heLensSlot.node,
    heHeatTex: this.heHeatSlot.node,
    heFlameTex: this.heFlameSlot.node,
    heSmokeTex: this.heSmokeSlot.node,
  });
  private readonly heBloomMaterial = createGlowMaterial({
    lighting: this.lighting,
    heFlare: true,
    effectsBloom: true,
    bloomSmoke: this.bloomSmoke.uniforms,
    heFlareTex: this.heSlot.node,
    heLensTex: this.heLensSlot.node,
  });

  /** Active native sprite textures currently bound to the TSL materials. */
  get spriteTextures() {
    return {
      fireAtlas: this.fireSlot.current,
      molotovCenter: this.molotovCenterSlot.current,
      molotovOutline: this.molotovOutlineSlot.current,
      incendiaryOutline: this.incendiaryOutlineSlot.current,
      incendiaryGas: this.incendiaryGasSlot.current,
      ignitionBurst: this.ignitionBurstSlot.current,
      heFlare: this.heSlot.current,
      heLens: this.heLensSlot.current,
      heHeat: this.heHeatSlot.current,
      heFlame: this.heFlameSlot.current,
      heSmoke: this.heSmokeSlot.current,
      flash: this.flashSlot.current,
    };
  }

  /** All TSL NodeMaterials owned by UtilityEffects (for WGSL verification). */
  get materials(): readonly NodeMaterial[] {
    return [
      this.puffMaterial,
      this.glowMaterial,
      this.flashMaterial,
      this.nativeFireMaterial,
      this.nativeIncendiaryMaterial,
      this.fireBloomMaterial,
      this.incendiaryBloomMaterial,
      this.nativeHeMaterial,
      this.heBloomMaterial,
    ];
  }

  setUtilitySprites(atlas: UtilitySpriteAtlas | null, supportsHdr = true): void {
    if (atlas === this.spriteAtlas && (atlas === null || supportsHdr === (this.incendiaryOutlineSlot.current !== null))) return;
    if (atlas !== this.spriteAtlas && this.smokeNoise) {
      const previous = this.smokeNoise;
      this.smokeNoise = new SmokeNoiseTextures(atlas);
      previous.dispose();
    }
    this.spriteAtlas = atlas;
    this.setSlot(this.flashSlot, atlas?.flashSprite == null ? null : createTexture(atlas.flashSprite, true, 'clamp'));
    const warm = atlas?.particles?.molotovWarm, gas = atlas?.particles?.molotovGas;
    const [defaultWarm, defaultWarmBloom, defaultGas, defaultGasBloom] = UTILITY_EFFECTS_CONFIG.defaultMolotovRadiance;
    this.molotovRadiance.value.set(
      warm?.overbright ?? defaultWarm,
      warm?.bloomOverbright ?? defaultWarmBloom,
      gas?.overbright ?? defaultGas,
      gas?.bloomOverbright ?? defaultGasBloom,
    );
    // The installed main emitter selects sequence IDs zero through two.
    const sheets = groundFireSheets(atlas, supportsHdr);
    this.fireSheets = sheets && atlas?.particles ? { ...sheets, particles: atlas.particles } : sheets;
    this.fireSheets?.layout.setSurface(this.fireSurface);
    this.setSlot(this.molotovCenterSlot, atlas === null ? null : createTexture(atlas.molotovCenter.texture, true, 'clamp'));
    this.setSlot(this.incendiaryGasSlot, atlas === null ? null : createTexture(atlas.incendiaryGas.texture, true, 'clamp'));
    this.setSlot(this.ignitionBurstSlot, atlas === null ? null : createTexture(atlas.ctIgnitionBurst.texture, true, 'clamp'));
    this.setSlot(this.molotovOutlineSlot, atlas === null ? null : createTexture(atlas.molotovOutline.texture, true, 'clamp'));
    this.setSlot(
      this.incendiaryOutlineSlot,
      atlas !== null && supportsHdr ? createTexture(atlas.incendiaryOutline.texture, false, 'clamp') : null,
    );
    this.setSlot(this.fireSlot, atlas !== null && this.fireSheets !== undefined ? createTexture(atlas.texture, true, 'clamp') : null);
    this.setSlot(this.heSlot, atlas === null ? null : createTexture(atlas.heFlare, true, 'clamp'));
    this.setSlot(this.heLensSlot, atlas === null ? null : createTexture(atlas.heLens, true, 'clamp'));
    this.setSlot(this.heHeatSlot, atlas === null ? null : createTexture(atlas.heFireballHeat.texture, false, 'clamp'));
    this.setSlot(this.heFlameSlot, atlas === null ? null : createTexture(atlas.heFireballFlame.texture, false, 'clamp'));
    this.setSlot(this.heSmokeSlot, atlas === null ? null : createTexture(atlas.heFireballSmoke.texture, true, 'clamp'));
  }

  private readonly effects = new Map<string, EffectVisual>();
  private readonly flying = new Map<string, FlyingVisual>();
  private readonly volumes = new Map<string, SmokeVolume>();
  private smokeRise: SmokeRiseCache | undefined;
  private map: MapScene | null = null;
  private fireSurface: GroundFireSurface | undefined;
  private smokeBlast: SmokeBlastField | undefined;
  private readonly shadows = new SmokeSunShadows();
  get smokeInputs() { return { clouds: this.volumes.values(), noise: this.smokeNoise }; }
  get blueNoise() { return (this.smokeNoise ??= new SmokeNoiseTextures(this.spriteAtlas)).dither; }
  get smokeLight() { return this.smokeLightAdapter; }
  get linearOutput() { return this.linearOutputFlag; }
  get smokeShadows() { return this.shadows.uniforms; }
  private smokeNoise: SmokeNoiseTextures | undefined;
  private readonly view = new Frustum();
  private readonly viewProjection = new Matrix4();
  private readonly depthVolumeBounds = new Box3();
  private readonly axis = new Vector3();
  /** Where the puffs were last ordered from. */
  private readonly eye = new Vector3();
  private readonly fireForward = new Vector3();
  private readonly nextFireForward = new Vector3();

  constructor(private readonly grenade: GrenadeFactory) {}

  /** Call after resolving opaque depth for this camera. The bloom geometry
   * borrows the direct draw's current instance buffer and world transform. */
  hasVisibleBloom(camera: Camera): boolean {
    if (!this.root.visible || this.bloomScene.children.length === 0) return false;
    camera.updateMatrixWorld();
    this.root.updateWorldMatrix(true, true);
    this.view.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
    let visible = false;
    for (const { bloom, glows } of this.effects.values()) {
      if (!bloom?.visible) continue;
      bloom.matrix.copy(glows.mesh.matrixWorld);
      bloom.matrixWorldNeedsUpdate = true;
      if (this.view.intersectsObject(glows.mesh)) visible = true;
    }
    return visible && this.bloomSmoke.prepare(this.volumes.values(), this.fallbackSmokeBounds(), this.view);
  }

  private *fallbackSmokeBounds(): Iterable<Box3> {
    for (const { smoke, puffs } of this.effects.values()) {
      if (!smoke || !puffs.mesh.visible) continue;
      yield puffs.mesh.geometry.boundingSphere!.getBoundingBox(this.depthVolumeBounds).applyMatrix4(puffs.mesh.matrixWorld);
    }
  }

  needsSceneDepth(camera: Camera): boolean {
    const parent = this.root.parent;
    if (parent !== null) {
      const scorch = projectedScorchByScene.get(parent);
      if (scorch?.visible && scorch.parent?.visible) return true;
    }
    if (this.volumes.size === 0 && this.effects.size === 0) return false;
    camera.updateMatrixWorld();
    this.root.updateWorldMatrix(true, true);
    this.view.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
    for (const { puffs, glows, field } of this.effects.values()) {
      if (field?.needsDepth && this.view.intersectsObject(field.mesh)) return true;
      if (glows.mesh.material !== this.glowMaterial && glows.mesh.visible && this.view.intersectsObject(glows.mesh)) return true;
      if (puffs.mesh.visible && this.view.intersectsObject(puffs.mesh)) return true;
    }
    for (const volume of this.volumes.values()) {
      const { object } = volume;
      if (object.visible && this.view.intersectsBox(volume.depthBounds(this.depthVolumeBounds))) return true;
    }
    return false;
  }

  setSceneDepth(texture: DepthTexture | null, near: number, far: number): void {
    this.sceneDepthBox.value = texture;
    this.lighting.sceneDepth.value = texture ?? this.placeholderDepth;
    this.lighting.hasSceneDepth.value = texture !== null ? 1 : 0;
    this.lighting.depthRange.value.set(near, far);
    for (const { field } of this.effects.values()) field?.setDepth(texture);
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

  private lightProbes: readonly MapLightProbe[] | null = null;

  setLightProbes(probes: readonly MapLightProbe[] | null): void {
    this.lightProbes = probes;
    setActorLightProbeVolume(this.effectProbes, probes);
    for (const volume of this.volumes.values()) {
      const { x, y, z } = volume.object.position;
      volume.setLightProbes(probes, [x, -z, y]);
    }
  }

  setMap(map: MapScene | null): void {
    this.setLightProbes(null);
    const { parent } = this.root;
    if (parent !== null) effectLighting.delete(parent);
    if (this.map?.ambient) effectLighting.delete(this.map.ambient);
    if (this.map?.sky?.ambient) effectLighting.delete(this.map.sky.ambient);
    const uniforms = this.effectProbes;
    this.actorProbeTexture?.dispose();
    this.actorProbeTexture = null;
    const probeGrid = map?.actorLighting;
    uniforms.actorProbes.value = this.placeholderActorProbes;
    uniforms.hasActorProbes.value = probeGrid != null;
    if (probeGrid != null) {
      const texture = new Data3DTexture(probeGrid.data, ...probeGrid.dimensions);
      texture.minFilter = texture.magFilter = LinearFilter;
      texture.needsUpdate = true;
      const [width, height, depth] = probeGrid.dimensions;
      uniforms.probeOrigin.value.set(...probeGrid.origin);
      uniforms.probeHalfTexel.value.set(0.5 / width, 0.5 / height, 0.5 / depth);
      uniforms.probeInvSize.value.copy(uniforms.probeHalfTexel.value).multiplyScalar(2 / probeGrid.step);
      this.actorProbeTexture = texture;
      uniforms.actorProbes.value = texture;
    }
    if (map !== null) {
      const lighting = { map, uniforms, depth: this.sceneDepthBox };
      if (parent !== null) effectLighting.set(parent, lighting);
      if (map.ambient) effectLighting.set(map.ambient, lighting);
      if (map.sky?.ambient) effectLighting.set(map.sky.ambient, lighting);
    }
    this.fireSurface = map === null ? undefined : new GroundFireSurface(map);
    this.fireSheets?.layout.setSurface(this.fireSurface);
    this.map = map;
    this.smokeBlast = undefined;
  }

  /** Active projectiles of the interpolated frame at `tick`; anything else is removed. */
  update(
    projectiles: readonly ReplayProjectileRecord[], tick: number, tickRate: number,
    blasts: readonly SmokeBlast[] = [],
    bulletTraces: readonly ReplayBulletTrace[] = [],
  ): void {
    const liveEffects = new Set<string>();
    const liveFlying = new Set<string>();
    const liveVolumes = new Set<string>();
    for (const projectile of projectiles) {
      if (!projectile.active) continue;
      if (projectile.phase === UTILITY_EFFECTS_CONFIG.flyingPhase) {
        liveFlying.add(projectile.id);
        this.updateFlying(projectile, tick, tickRate);
      } else if (projectile.smoke_field !== undefined) {
        liveVolumes.add(projectile.id);
        let volume = this.volumes.get(projectile.id);
        if (volume === undefined) {
          this.smokeNoise ??= new SmokeNoiseTextures(this.spriteAtlas);
          volume = new SmokeVolume();
          this.volumes.set(projectile.id, volume);
          this.root.add(volume.object);
        }
        const { age, life } = ageOf(projectile, tick, tickRate);
        volume.object.position.fromArray(sourcePoint(projectile.position));
        volume.setLightProbes(this.lightProbes, projectile.position);
        const { density } = smokeEnvelope(age, life);
        const growth = smoothstep(SMOKE_VOLUME_ONSET_SECONDS, SMOKE_GROW_SECONDS, age);
        const progress = (age - SMOKE_VOLUME_ONSET_SECONDS) / (SMOKE_GROW_SECONDS - SMOKE_VOLUME_ONSET_SECONDS);
        const weights = growth > 0 && progress < 1 ? smokeRiseWeights[Math.floor(progress * SMOKE_RISE_PHASES)] : undefined;
        const opacity = weights === undefined ? growth : Math.min(1, growth * SMOKE_RISE_OPACITY_GAIN);
        const blastField = blasts.length === 0 ? undefined : (this.smokeBlast ??= new SmokeBlastField(this.map));
        let sample = sampleSmokeField(projectile.smoke_field, tick, tickRate);
        if (weights !== undefined || blastField !== undefined) {
          const transform = (runs: SmokeVoxelRuns): SmokeVoxelRuns => {
            const disturbed = blastField?.runs(projectile.id, runs, projectile.position, projectile.start_tick, blasts, tick, tickRate) ?? runs;
            return weights === undefined ? disturbed : (this.smokeRise ??= new SmokeRiseCache()).runs(disturbed, weights);
          };
          sample = transformSmokeField(sample, transform);
        }
        volume.set(sample, opacity * density, age, projectile.smoke_color);
        volume.setBlastLight(blastField?.light(projectile.position, projectile.start_tick, blasts, tick, tickRate) ?? null);
        volume.setBulletTraces(bulletTraces, tick, tickRate, projectile.start_tick);
      } else {
        liveEffects.add(projectile.id);
        const cover = UTILITY_EFFECTS_CONFIG.heKinds.has(projectile.kind)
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

  setReplayFrames(frames: readonly ReplayFrameRecord[]): void {
    this.replayFrames = frames;
    this.molotovBirths.clear();
    this.incendiaryHeadings.clear();
  }

  private updateEffect(projectile: ReplayProjectileRecord, tick: number, tickRate: number, smokeCover: number): void {
    let visual = this.effects.get(projectile.id);
    if (visual === undefined) {
      const puffs = new InstanceLayer<Puff>(this.puffMaterial, [['puffCentre', 3], ['puffShape', 4], ['puffMotion', 4], ['puffTint', 3]], (puff, [at, shape, motion, tint], index, centre) => {
        const reach = relative(puff.position, centre, at!, index * 3);
        shape!.set([puff.size, puff.alpha, puff.shade, puff.disc ? 1 : 0], index * 4);
        tint!.set(puff.tint ?? WHITE_TINT, index * 3);
        // The shader compares world heights: Source Z is world Y.
        motion!.set([puff.seed, puff.spin, puff.thin, puff.ground === -Infinity ? UTILITY_EFFECTS_CONFIG.noGroundSentinel : puff.ground], index * 4);
        return reach + puff.size;
      });
      const fields: [string, number][] = [['glowCentre', 3], ['glowShape', 4], ['glowMotion', 3], ['glowColor', 3]];
      if (utilityLook(projectile.kind) === UTILITY_LOOK.fire) fields.push(['fireCropped', 4], ['fireUncropped', 4]);
      if (utilityLook(projectile.kind) === UTILITY_LOOK.he) fields.push(['heHeatRect', 4], ['heFlameRect', 4], ['heSmokeRect', 4], ['heSmokeCrop', 4]);
      const glows = new InstanceLayer<Glow>(this.glowMaterial, fields, (glow, [at, shape, motion, color, cropped, uncropped, smokeRect, smokeCrop], index, centre) => {
        if (glow.fireFrame !== undefined) {
          cropped!.set(glow.fireFrame.cropped, index * 4);
          uncropped!.set(glow.fireFrame.uncropped, index * 4);
        }
        if (glow.heFrames !== undefined) {
          cropped!.set(glow.heFrames.heat.uncropped, index * 4);
          if (glow.heFrames.flame) uncropped!.set(glow.heFrames.flame.uncropped, index * 4);
          smokeRect!.set(glow.heFrames.smoke.uncropped, index * 4);
          smokeCrop!.set(glow.heFrames.smoke.cropped, index * 4);
        }
        const reach = relative(glow.position, centre, at!, index * 3);
        const weights = glow.receiverWeights;
        shape!.set([glow.width, weights?.[3] ?? glow.heFrames?.exposed ?? glow.height, UTILITY_GLOW_CODE[glow.kind], glow.intensity], index * 4);
        motion!.set(weights
          ? [weights[0], weights[1], weights[2]]
          : [glow.seed, glow.trailLift ?? glow.time,
            glow.heFrames ? Number(glow.heFrames.flame !== undefined) : glow.trailViolet ?? glow.cover], index * 3);
        color!.set(glow.color, index * 3);
        return reach + glow.width + glow.height + SPRITE_PULL;
      });
      const group = new Group();
      group.add(puffs.mesh, glows.mesh);
      visual = { group, puffs, glows, smoke: utilityLook(projectile.kind) === UTILITY_LOOK.smoke, shown: { puffs: [], centre: projectile.position } };
      this.effects.set(projectile.id, visual);
      this.root.add(group);
    }
    visual.group.position.fromArray(sourcePoint(projectile.position));
    const look = utilityLook(projectile.kind);
    const nativeFire = this.fireSheets !== undefined && look === UTILITY_LOOK.fire;
    const nativeHe = this.spriteAtlas !== null && look === UTILITY_LOOK.he;
    let birthTicks: ReadonlyMap<string, number> | undefined;
    if (look === UTILITY_LOOK.fire) {
      birthTicks = this.molotovBirths.get(projectile.id);
      if (!birthTicks) {
        birthTicks = molotovSiteBirths(this.replayFrames, projectile);
        this.molotovBirths.set(projectile.id, birthTicks);
      }
      if (visual.field === undefined) {
        visual.field = new GroundFireField();
        this.root.add(visual.field.mesh);
      }
      this.smokeNoise ??= new SmokeNoiseTextures(this.spriteAtlas);
      visual.field.update(projectile, tick, tickRate, birthTicks, this.smokeNoise.volume);
    }
    const isIncendiary = projectile.kind === UTILITY_EFFECTS_CONFIG.incendiaryKind;
    let heading: number | undefined;
    if (nativeFire && isIncendiary) {
      heading = this.incendiaryHeadings.get(projectile.id);
      if (heading === undefined) {
        heading = incendiaryHeading(this.replayFrames, projectile, tickRate);
        this.incendiaryHeadings.set(projectile.id, heading);
      }
    }
    const { puffs, glows } = effectParts(projectile, tick, tickRate, smokeCover, this.fireSheets, this.spriteAtlas ?? undefined, birthTicks, heading);
    const showFlare = nativeHe && glows.some(({ kind }) => kind === 'heFlare' || kind === 'heLens');
    const nativeFlash = this.flashSlot.current !== null && look === UTILITY_LOOK.flash;
    visual.glows.mesh.material = nativeFire
      ? (isIncendiary ? this.nativeIncendiaryMaterial : this.nativeFireMaterial)
      : nativeHe ? this.nativeHeMaterial : nativeFlash ? this.flashMaterial : this.glowMaterial;
    visual.shown = { puffs, centre: projectile.position };
    visual.puffs.set(farToNear(puffs, this.eye), projectile.position);
    if (nativeFire && isIncendiary) {
      visual.incendiary = sortIncendiary([...glows], this.fireForward);
      visual.glows.set(visual.incendiary, projectile.position);
    } else if (nativeHe) {
      visual.he = sortHe([...glows], this.fireForward);
      visual.glows.set(heCameraGlows(visual.he, this.spriteAtlas?.particles?.heLens, this.eye, projectile.position), projectile.position);
    } else {
      delete visual.incendiary;
      delete visual.he;
      visual.glows.set(glows, projectile.position);
    }
    const bloomMaterial = showFlare ? this.heBloomMaterial : nativeFire
      ? (isIncendiary ? this.incendiaryBloomMaterial : this.fireBloomMaterial)
      : null;
    if (bloomMaterial && !visual.bloom) {
      visual.bloom = new Mesh(visual.glows.mesh.geometry, bloomMaterial);
      visual.bloom.matrixAutoUpdate = false;
      this.bloomScene.add(visual.bloom);
    }
    if (visual.bloom) {
      visual.bloom.geometry = visual.glows.mesh.geometry;
      if (bloomMaterial) visual.bloom.material = bloomMaterial;
      visual.bloom.visible = showFlare || (nativeFire && glows.some(({ fireFrame, intensity }) => fireFrame !== undefined && intensity > 0));
    }
  }

  /** Reorder blended particles when their camera changes during a pause. */
  prepare(camera: Camera, overview = false): void {
    for (const { object, scale } of this.flying.values()) {
      const size = overview
        ? Math.max(1, Math.min(UTILITY_EFFECTS_CONFIG.overviewMaxScale, object.position.distanceTo(camera.position) / UTILITY_EFFECTS_CONFIG.overviewScaleDistance))
        : 1;
      object.scale.copy(scale).multiplyScalar(size);
    }
    camera.getWorldDirection(this.nextFireForward);
    const turned = !this.fireForward.equals(this.nextFireForward);
    const moved = !this.eye.equals(camera.position);
    if (turned) {
      this.fireForward.copy(this.nextFireForward);
    }
    if (moved) this.eye.copy(camera.position);
    if (!moved && !turned) return;
    for (const { incendiary, he, glows, puffs, shown } of this.effects.values()) {
      if (turned && incendiary) glows.set(sortIncendiary(incendiary, this.fireForward), shown.centre);
      if (he && (turned || this.spriteAtlas?.particles?.heLens.distanceAlpha)) {
        if (turned) sortHe(he, this.fireForward);
        glows.set(heCameraGlows(he, this.spriteAtlas?.particles?.heLens, this.eye, shown.centre), shown.centre);
      }
      if (moved) puffs.set(farToNear(shown.puffs, this.eye), shown.centre);
    }
  }

  private removeEffect(visual: EffectVisual): void {
    visual.field?.dispose();
    visual.bloom?.removeFromParent();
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
    this.setMap(null);
    this.smokeNoise?.dispose();
    this.smokeNoise = undefined;
    this.shadows.dispose();
    this.bloomSmoke.dispose();
    this.setUtilitySprites(null);
    this.nativeHeMaterial.dispose();
    this.heBloomMaterial.dispose();
    this.fireBloomMaterial.dispose();
    this.incendiaryBloomMaterial.dispose();
    this.nativeIncendiaryMaterial.dispose();
    this.nativeFireMaterial.dispose();
    this.flashMaterial.dispose();
    this.puffMaterial.dispose();
    this.glowMaterial.dispose();
    this.noise.dispose();
    this.placeholderDepth.dispose();
    this.placeholderSprite.dispose();
  }
}
