import { MathUtils } from 'three';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayFrameRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick } from '../map/replayModel';
import { FIRE_MOTION_STEP as motionStep, fireCurve, fireFrameAt, fireMovement as movement, fireStepDamping, type FireCurveKey, type FireSequence } from './fireSheetAnimation';
import type { GroundFireLayout } from './groundFireLayout';
import type { FireClimbContact } from './groundFireSurface';
import type { groundFireOutline } from './groundFireOutline';
import type { FireSheets } from './groundFireSprites';
import type { Point3 } from './sceneMath';
import { clamp01, flameSeed, generator, type Glow, particleCurve, particleGrowth, particleLinearColor,
  particleRange, seedOf, smoothstep, TAU } from './utilityParticles';

const { lerp } = MathUtils;
type AuthoredFireSheets = FireSheets & Pick<UtilitySpriteAtlas, 'particles'>;
const flameFrames: readonly FireCurveKey[] = [[0, 0, 0.88832], [0.291066, 0.25856, 1.085867], [1, 1, 0.245378]];
const gasFrames: readonly FireCurveKey[] = [[0, 0, 1.583555], [0.321454, 0.50904, 1.085867], [1, 1, 1.394114]];
const forceCurve = (start: number): readonly FireCurveKey[] => [[start, 1, -4.5091], [0.492225, 0.28864, -0.577116], [0.903327, 0, 0.03677]];
const flameForce = forceCurve(0.199674), gasForce = forceCurve(0.193858);
const linearColor = (value: number) => MathUtils.clamp(((value / 255 + 0.055) / 1.055) ** 2.4, 0, 1);

const INCENDIARY_CONFIG = {
  goldenStep: 0.61803398875,
  centerSeedOffset: 0.382,
  fillSeedOffset: 0.754877666,
  damping: {
    origin: fireStepDamping(0.8),
    fill: fireStepDamping(0.95),
    trail: fireStepDamping(0.99),
    spray: fireStepDamping(0.9),
  },
  /** Calibrated direct/bloom coverage for reconstructed cells. */
  coverage: {
    center: 0.26,
    fill: 0.04375,
  },
  heading: {
    maxLookbackQuarterSeconds: 4,
    maxDistanceSq: 128 ** 2,
    flyingPhase: 'flying',
    incendiaryKind: 'incendiary',
  },
  ignitionBurst: {
    visibleUntilSeconds: 1.65,
    fadeStartSeconds: 0.72,
    yawDeflectionRad: 2.05,
    spread: 0.65,
    count: 6,
    radiusBiasMidpoint: 0.405,
    defaultRadius: [0.5, 1.5] as const,
    defaultLife: [2, 4] as const,
    defaultFadeOut: [0.3, 0.4] as const,
    defaultGravityZ: 15,
    defaultGrowth: [1, 21, 0.8] as const,
    sizeScale: 4.05,
    radiusMix: 0.65,
    intensityGain: 3,
    cover: 0.15,
    tint: [1, 1.1, 0.95] as Point3,
  },
  ignitionSpray: {
    maxAgeSeconds: 1,
    count: 5,
    velocityScaleXY: 0.55,
    jitterAgeScale: 0.25,
    trailSampleBackSeconds: 0.125,
    baseRadius: 8,
    intensityGain: 0.45,
    tint: [linearColor(251), linearColor(202), linearColor(159)] as Point3,
  },
  emission: {
    durationSeconds: 10,
    stepsPerSecond: 64,
    initialRate: 10,
    rateDecayPerSecond: 0.5,
    gasFadeEndSeconds: 9,
    settledRate: 5,
    lateStartCutoffSeconds: 11.5,
    maxParticleElapsed: 1.5,
  },
  climb: {
    maxStopSeconds: 7,
    fadeRange: [5.97, 7.4] as const,
    maxSequences: 3,
    maxSpeed: 100,
    upwardAcceleration: 200,
    maxLength: 80,
    intensityGain: 0.18,
  },
} as const;

const { origin: originDamping, fill: fillDamping, trail: trailDamping, spray: sprayDamping } = INCENDIARY_CONFIG.damping;
const ignitionFrames: readonly FireCurveKey[] = [[0, 0, 1.224773], [0.27708, 0.33936, 1.072186], [1, 1, 0.687732]];
const sprayFrames: readonly FireCurveKey[] = [[0, 0, 2.210431], [0.185194, 0.40936, 1.346163], [0.996572, 0.97184, 0.385362]];
const climbFrames: readonly FireCurveKey[] = [[0, 0, 7.235429], [0.029035, 0.21008, 1.76], [0.402341, 0.61408, 0.798875], [1, 0.98576, 0.344945]];
const climbAlpha: readonly FireCurveKey[] = [
  [0, 0, 2.793104], [0.072321, 0.202, 5.438571], [0.139654, 0.75952, 3.199901],
  [0.321704, 1, 0.135], [0.498765, 0.808, -2.018985], [0.640914, 0.35552, -2.487857],
  [0.778074, 0.11312, -1.096615], [0.965111, 0, -0.50949], [1, 0, 0],
];
const bias = (u: number, midpoint: number) => u / (1 + (1 / midpoint - 2) * (1 - u));

/** Estimate CP0's yaw from the same thrower's final flight sample. */
export function incendiaryHeading(frames: readonly ReplayFrameRecord[], record: ReplayProjectileRecord, tickRate: number): number {
  const cfg = INCENDIARY_CONFIG.heading;
  const prior = frames[frameIndexAtTick(frames, record.start_tick - 1)];
  if (!prior || record.start_tick - prior.tick > tickRate / cfg.maxLookbackQuarterSeconds || record.owner_id === null) return 0;
  let distance: number = cfg.maxDistanceSq;
  let heading = 0;
  for (const flight of prior.projectiles) {
    if (flight.phase !== cfg.flyingPhase || flight.kind !== cfg.incendiaryKind || flight.owner_id !== record.owner_id) continue;
    const dx = record.position[0] - flight.position[0], dy = record.position[1] - flight.position[1];
    const dz = record.position[2] - flight.position[2];
    const squared = dx * dx + dy * dy + dz * dz;
    if (squared < distance) {
      distance = squared;
      heading = Math.atan2(dy, dx);
    }
  }
  return heading;
}

/** Instantaneous emitter in incendiary_explosion → molotov_explosion_child_fireball2. */
export function incendiaryIgnitionBurst(glows: Glow[], record: ReplayProjectileRecord, age: number, sheets: AuthoredFireSheets, heading: number): void {
  const cfg = INCENDIARY_CONFIG.ignitionBurst;
  const sequences = sheets.ctIgnitionBurst;
  const profile = sheets.particles?.fireball;
  // The native core is visible at +43 ticks and has cleared by +113 ticks.
  // Fade the visible burst independently of the authored sheet clock.
  const visibleUntil = cfg.visibleUntilSeconds;
  if (!sequences.length || age >= visibleUntil) return;
  const visibility = 1 - smoothstep(cfg.fadeStartSeconds, visibleUntil, age);
  const [x, y, z] = record.position;
  // The final flight sample gives the approach yaw. Apply the calibrated
  // deflection from that basis and keep CP0 at the recorded contact.
  const yaw = heading - cfg.yawDeflectionRad;
  const forwardX = Math.cos(yaw), forwardY = Math.sin(yaw);
  const spread = cfg.spread;
  for (let ordinal = 0; ordinal < cfg.count; ordinal++) {
    const key = `${record.id}:${ordinal}`;
    const random = generator(seedOf(key));
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    // The standard radius bias -0.19 maps to midpoint 0.405. The lifetime's
    // exponential bias -0.105263 maps to an exponent of approximately two.
    const radiusAtBirth = particleRange(profile?.radius ?? cfg.defaultRadius, bias(random(), cfg.radiusBiasMidpoint));
    const lifetime = particleRange(profile?.life ?? cfg.defaultLife, random() ** 2);
    if (age >= lifetime) continue;
    const fade = clamp01((lifetime - age) / particleRange(profile?.fadeOut ?? cfg.defaultFadeOut, random()));
    const rollSign = random() < 0.5 ? -1 : 1;
    const azimuth = TAU * random();
    const vertical = 2 * random() - 1;
    const reach = 0.5 * Math.cbrt(random());
    const horizontal = reach * Math.sqrt(1 - vertical * vertical);
    const birth: Point3 = [x + horizontal * Math.cos(azimuth), y + horizontal * Math.sin(azimuth), z + reach * vertical];
    // The sphere initializer produces CP-local velocity. Replay lacks the
    // engine noise phase, so sample the authored noise bounds once per card.
    const speed = lerp(50, 250, random());
    const vx = 1.15 * lerp(150 * forwardX + 50, forwardX * speed + lerp(20, 80, random()), spread);
    const vy = 1.15 * lerp(150 * forwardY, forwardY * speed + lerp(-100, 100, random()), spread);
    const vz = 0.55 * lerp(80, lerp(0, 60, random()) + lerp(0, 100, random()), spread);
    const damping = profile?.drag == null ? fillDamping : fireStepDamping(1 - profile.drag);
    const positionAt = (seconds: number): Point3 => [
      birth[0] + movement(seconds, vx, 0, damping),
      birth[1] + movement(seconds, vy, 0, damping),
      birth[2] + movement(seconds, vz, profile?.gravity?.[2] ?? cfg.defaultGravityZ, damping),
    ];
    const position = sheets.layout.ignitionPosition(`${key}:${x},${y},${z}:${heading}`, visibleUntil, age, positionAt);
    const u = age / lifetime;
    const size = cfg.sizeScale * lerp(1, radiusAtBirth, cfg.radiusMix) * particleGrowth(profile?.growth ?? cfg.defaultGrowth, u);
    glows.push({
      position, width: size, height: 0, kind: 'ctIgnitionBurst',
      intensity: cfg.intensityGain * fade * visibility, seed: rollSign, time: age, cover: cfg.cover, color: cfg.tint,
      fireFrame: fireFrameAt(sequence, profile?.frameCurve ? particleCurve(profile.frameCurve, u) : fireCurve(ignitionFrames, u)),
    });
  }
}

/** The secondary spray starts behind CP0 and uses the desaturated warm sheet. */
export function incendiaryIgnitionSpray(glows: Glow[], record: ReplayProjectileRecord, age: number, sheets: FireSheets, heading: number): void {
  const cfg = INCENDIARY_CONFIG.ignitionSpray;
  const sequences = sheets.incendiaryGas;
  if (age >= cfg.maxAgeSeconds || !sequences.length) return;
  const [x, y, z] = record.position;
  // Reconstruct CP0 from the thrower's approach. The spray's local axes are
  // tangential to the impact, with the long branch along the cross-throw axis.
  const c = Math.sin(heading), s = -Math.cos(heading);
  for (let i = 0; i < cfg.count; i++) {
    const key = `${record.id}:spray:${i}`;
    const random = generator(seedOf(key));
    const localX = lerp(-500, -200, random()), localY = lerp(-250, 250, random());
    const vx = cfg.velocityScaleXY * (c * localX - s * localY), vy = cfg.velocityScaleXY * (s * localX + c * localY);
    const vz = lerp(0, 450, random()) + lerp(100, 150, random());
    const accel = -550 + lerp(-250, 250, random());
    const birth: Point3 = [x + lerp(-10, 10, random()), y + lerp(-10, 10, random()), z + lerp(2, 5, random())];
    const t = age + cfg.jitterAgeScale * random();
    if (t >= 1) continue;
    const positionAt = (seconds: number): Point3 => [
      birth[0] + movement(seconds, vx, 0, sprayDamping),
      birth[1] + movement(seconds, vy, 0, sprayDamping),
      birth[2] + movement(seconds, vz, accel, sprayDamping),
    ];
    const contactKey = `${key}:${record.position.join(',')}:${heading}`;
    const position = sheets.layout.ignitionPosition(contactKey, cfg.maxAgeSeconds, age, positionAt);
    const previous = sheets.layout.ignitionPosition(contactKey, cfg.maxAgeSeconds, Math.max(0, age - cfg.trailSampleBackSeconds), positionAt);
    const dx = position[0] - previous[0], dy = position[1] - previous[1], dz = position[2] - previous[2];
    const travel = Math.hypot(dx, dy, dz);
    const radius = cfg.baseRadius * lerp(1, 3, t);
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    glows.push({
      position, kind: 'ctIgnitionSpray', width: radius, height: radius + travel,
      intensity: cfg.intensityGain * smoothstep(0, 0.15, t) * (1 - smoothstep(0.5, 1, t)),
      seed: Math.atan2(dy, dx), trailLift: travel === 0 ? 0 : dz / travel, time: t, cover: 0, color: cfg.tint,
      fireFrame: fireFrameAt(sequence, fireCurve(sprayFrames, t)),
    });
  }
}

// Both continuous emitters start at CP0 at 10/s and reach 5/s after ten
// seconds. The gas ramps up for its first second and fades between 8 and 9.
// Integrate once; any replay tick can then select just its living particles.
function emissionTimes(gas: boolean): number[] {
  const { durationSeconds, stepsPerSecond, initialRate, rateDecayPerSecond, gasFadeEndSeconds } = INCENDIARY_CONFIG.emission;
  const times: number[] = [];
  let total = 0;
  for (let step = 1; step <= durationSeconds * stepsPerSecond; step++) {
    const t = (step - 0.5) / stepsPerSecond;
    total += (initialRate - t * rateDecayPerSecond) / stepsPerSecond * (gas ? clamp01(t) * clamp01(gasFadeEndSeconds - t) : 1);
    if (total >= times.length + 1) times.push(step / stepsPerSecond);
  }
  return times;
}
const flameBirths = emissionTimes(false), gasBirths = emissionTimes(true);

/** Filltest launches along the contact normal and main_center counters it.
 * Start with the contact-plane pose and integrate the remaining buoyancy.
 * The replay does not carry the parent's live displacement or velocity. */
export function incendiaryCenterGlows(
  glows: Glow[], point: Point3, origin: Point3, pointSeed: number, age: number, life: number,
  parentRadius: number, sequences: readonly FireSequence[],
): void {
  const seed = (pointSeed + INCENDIARY_CONFIG.centerSeedOffset) % 1;
  const dx = origin[0] - point[0], dy = origin[1] - point[1];
  const distance = Math.hypot(dx, dy);
  const distanceScale = lerp(1.5, 0.85, clamp01((distance - 60) / 90));
  const phase = generator(seed)();
  const stop = Math.min(age, life);
  const taper = clamp01(stop - 6);
  const latest = Math.floor(Math.min(stop, 6) + taper * (1 - 0.5 * taper) + phase);
  for (let cycle = latest; cycle >= Math.max(1, latest - 1); cycle--) {
    const emission = cycle - phase;
    const born = emission < 6 ? emission : 7 - Math.sqrt(Math.max(0, 1 - 2 * (emission - 6)));
    const random = generator((seed + cycle * INCENDIARY_CONFIG.goldenStep) % 1);
    const elapsed = age - born;
    const t = elapsed / lerp(0.75, 1.5, random());
    if (t >= 1) continue;
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    const radius = 1.1 * MathUtils.clamp(parentRadius * 0.75 * distanceScale * lerp(0.6, 1, smoothstep(0, 1, t)), 10, 55);
    const z = point[2] + lerp(-5, 2, random());
    const intensity = INCENDIARY_CONFIG.coverage.center * lerp(0.392157, 0.588235, random()) * smoothstep(0, lerp(0.1, 0.15, random()), t)
      * (1 - smoothstep(0.5, 1, t));
    const roll = MathUtils.degToRad(lerp(-60, 90, random()));
    // The filltest parent is traced four units above the receiving surface.
    // Its child inherits that contact and accelerates toward the origin CP.
    const rise = 4 + movement(elapsed, 0, 15, fillDamping);
    const pull = Math.min(1, movement(elapsed, 0, 30, fillDamping) / Math.max(1, distance));
    const x = point[0] + dx * pull + lerp(-5, 5, random());
    const y = point[1] + dy * pull + lerp(-5, 5, random());
    glows.push({
      position: [x, y, z + rise], kind: 'center', width: radius, height: radius * 2,
      seed: roll, time: t, intensity, cover: 0, color: [1, 0.86, 0.62], fireFrame: fireFrameAt(sequence, t),
    });
  }
}

/** A floor-aligned card approximates the napalm isosurface on each retained
 * filltest cell. Multiple implicit children collapse to one live sample. */
export function incendiaryFillGlow(
  glows: Glow[], point: Point3, pointSeed: number, age: number, life: number,
  parentRadius: number, sequences: readonly FireSequence[],
): void {
  if (!sequences.length) return;
  const seed = (pointSeed + INCENDIARY_CONFIG.fillSeedOffset) % 1;
  const cycle = Math.floor(Math.min(age, life * 0.9, 6.5) * 2 + seed);
  const born = (cycle - seed) / 2;
  if (born < 0) return;
  const random = generator((seed + cycle * INCENDIARY_CONFIG.goldenStep) % 1);
  const elapsed = age - born;
  const t = elapsed / lerp(0.5, 0.75, random());
  if (t >= 1) return;
  const growth = t / (1 + (1 / 0.8 - 2) * (1 - t));
  const radius = MathUtils.clamp(parentRadius * 1.5, 40, 75) * lerp(0.3, 0.2, growth);
  const altitude = 3 + movement(elapsed, 10 * random(), -10, fillDamping);
  const sequence = sequences[Math.floor(random() * sequences.length)]!;
  glows.push({
    position: [point[0], point[1], point[2] + altitude], kind: 'incendiaryFill',
    // Spread the merged implicit surface's energy over one floor card.
    width: 2.5 * radius, height: 0, seed: TAU * random(), time: t, cover: 0, color: [1, 0.62, 0.26],
    intensity: INCENDIARY_CONFIG.coverage.fill * smoothstep(0, 0.15, t) * (1 - smoothstep(0.9, 1, t)), fireFrame: fireFrameAt(sequence, t),
  });
}

/** The authored trail reads scratch vector 17, which starts five units
 * outward from the contact and accumulates the normal during movement. */
export function incendiaryTrails(
  glows: Glow[], outline: ReturnType<typeof groundFireOutline>, age: number, life: number,
  sequences: readonly FireSequence[], layout: GroundFireLayout,
): void {
  for (const anchor of outline) {
    const { position, heading, seed } = anchor;
    const latest = Math.floor(Math.min(age, life * 0.9) * 2 + seed);
    if (latest < 1) continue;
    const x = Math.cos(heading), y = Math.sin(heading);
    const { reach, floor: landing } = layout.incendiaryRibbonPath(anchor);
    for (let cycle = latest; cycle >= Math.max(1, latest - 2); cycle--) {
      const elapsed = age - (cycle - seed) / 2;
      const random = generator((seed + cycle * INCENDIARY_CONFIG.goldenStep) % 1);
      const t = elapsed / lerp(0.5, 1.5, random());
      if (t >= 1) continue;
      const sequence = sequences[Math.floor(random() * sequences.length)]!;
      const growth = t / (1 + (1 / 0.85 - 2) * (1 - t));
      const radius = lerp(20, 30, random()) * lerp(0.5, 1, growth);
      const drift = Math.min(reach, movement(elapsed, 60, 0, trailDamping));
      const floor = lerp(position[2], landing, reach === 0 ? 0 : drift / reach);
      const tip: Point3 = [position[0] - drift * x, position[1] - drift * y, floor + movement(elapsed, 0, 20, trailDamping)];
      // Scratch 17 drifts outward as the visible particle moves inward.
      const lengthXY = 5 + drift + 0.25 * elapsed / motionStep;
      const rise = tip[2] - position[2];
      const distance = Math.hypot(lengthXY, rise);
      const length = Math.min(80, distance * lerp(0.75, 1.2, random()));
      glows.push({
        position: tip, kind: 'outline', width: Math.min(1.2 * radius, length * 0.5), height: length,
        seed: heading, trailLift: rise / distance, time: t,
        intensity: smoothstep(0, lerp(0.05, 0.1, random()), t) * (1 - smoothstep(lerp(0.1, 0.2, random()), 1, t)),
        cover: 1, color: [1, 1, 1], fireFrame: fireFrameAt(sequence, t),
      });
    }
  }
}

export function incendiaryClimbingTrails(
  glows: Glow[], contacts: readonly FireClimbContact[], age: number, life: number,
  sequences: readonly FireSequence[],
): void {
  const cfg = INCENDIARY_CONFIG.climb;
  const stop = Math.min(age, life * 0.9, cfg.maxStopSeconds);
  const fade = 1 - smoothstep(cfg.fadeRange[0], cfg.fadeRange[1], age);
  for (const { position, normal } of contacts) {
    const seed = flameSeed(position);
    const cycle = Math.floor(stop + seed);
    if (cycle < 1) continue;
    const elapsed = age - (cycle - seed);
    const random = generator((seed + cycle * INCENDIARY_CONFIG.goldenStep) % 1);
    const t = elapsed / lerp(0.45, 1, random());
    if (t >= 1) continue;
    const sequence = sequences[Math.floor(random() * Math.min(cfg.maxSequences, sequences.length))]!;
    const speed = Math.min(cfg.maxSpeed, lerp(40, 120, random()));
    const rise = Math.min(cfg.maxSpeed * elapsed, movement(elapsed, speed, cfg.upwardAcceleration, trailDamping));
    const outward = movement(elapsed, lerp(5, 15, random()), 0, trailDamping);
    const lift = Math.max(0, rise - 0.1 * elapsed / motionStep);
    const distance = Math.hypot(outward, lift);
    if (distance === 0) continue;
    const length = Math.min(cfg.maxLength, distance);
    const radius = lerp(5, 15, random()) * lerp(0.5, 1.5, bias(t, 0.85));
    glows.push({
      position: [position[0] + normal[0] * outward, position[1] + normal[1] * outward, position[2] + rise],
      kind: 'incendiaryClimb', width: Math.min(radius, length * 0.5), height: length,
      seed: Math.atan2(normal[1], normal[0]), trailLift: -lift / distance, time: t, cover: 0,
      intensity: cfg.intensityGain * fade * fireCurve(climbAlpha, t), color: [1, 1, 1],
      fireFrame: fireFrameAt(sequence, fireCurve(climbFrames, t)),
    });
  }
}

/** incendiary_fire01 emits two independent systems at the inferno origin.
 * Its CP3.x controls duration. Fire points only drive the separate filler. */
export function incendiaryFlames(glows: Glow[], record: ReplayProjectileRecord, age: number, life: number, sheets: AuthoredFireSheets): void {
  const em = INCENDIARY_CONFIG.emission;
  const seed = seedOf(record.id);
  for (const gas of [false, true]) {
    const sequences = gas ? sheets.incendiaryGas : sheets.incendiaryFire;
    if (!sequences.length) continue;
    const profile = gas ? sheets.particles?.incendiaryGas : sheets.particles?.incendiaryFlame;
    const growth = profile?.growth ?? (gas ? [0.8, 1.2, 0.75] : [0.9, 1.25, 0.8]);
    const damping = profile?.drag == null ? originDamping : fireStepDamping(1 - profile.drag);
    const births = gas ? gasBirths : flameBirths;
    const stop = Math.min(age, 0.9 * life);
    // The small-flame rate settles at 5/s. Gas has already stopped by then.
    const last = births.length + (gas ? 0 : Math.max(0, Math.floor((stop - em.durationSeconds) * em.settledRate)));
    const first = !gas && age > em.lateStartCutoffSeconds ? births.length + Math.floor((age - em.lateStartCutoffSeconds) * em.settledRate) : 0;
    for (let i = first; i < last; i++) {
      const born = births[i] ?? em.durationSeconds + (i - births.length + 1) / em.settledRate;
      if (born > stop) break;
      const elapsed = age - born;
      if (elapsed >= em.maxParticleElapsed) continue;
      const random = generator((seed + (i + (gas ? 0.5 : 0)) * INCENDIARY_CONFIG.goldenStep) % 1);
      const lifetime = gas ? particleRange(profile?.lifeCurve ?? [0.75, 1.5], clamp01(born))
        : particleRange(profile?.life ?? [0.75, 1.35], random());
      const t = elapsed / lifetime;
      if (t >= 1) continue;
      const scale = fireCurve(gas ? gasForce : flameForce, born / life);
      const base = (gas ? lerp(24, 55, clamp01(born / 0.65)) : particleRange(profile?.radius ?? [28, 45], random())) * lerp(0.35, 1, scale);
      const radius = base * particleGrowth(growth, t);
      const azimuth = TAU * random();
      // CreateWithinSphereTransform keeps the radius from a uniform unit ball
      // and projects its normalized direction onto XY via distance bias.
      const reach = Math.cbrt(random()) * lerp(5, 40, clamp01((born - 2) / 6));
      const x = record.position[0] + reach * Math.cos(azimuth), y = record.position[1] + reach * Math.sin(azimuth);
      const floor = sheets.layout.groundAt(record.position, x, y);
      if (floor === null) continue;
      // The gas draw sits lower over the reconstructed render-mesh contact
      // than a literal placement offset over the native collision trace.
      const birthZ = floor + (gas ? 10 + Math.max(0, base - 30) * 0.15 : 5) + base * 0.1;
      const initialVelocity = random() * 20;
      // The initializer stores the CP curve in scratch 27 at birth. The force
      // operator uses that stored value throughout this particle's lifetime.
      const rise = movement(elapsed, initialVelocity, 200 * scale, damping);
      const sequence = sequences[Math.floor(random() * sequences.length)]!;
      const tint = random();
      const birthAlpha = (gas ? 2 : 1) * particleRange(profile?.alpha ?? (gas ? [0.784314, 0.980392] : [0.470588, 0.588235]), random());
      const alpha = gas && t < 0.5
        ? lerp(1, birthAlpha, smoothstep(0, 0.5, t))
        : birthAlpha * (1 - smoothstep(gas ? 0.5 : 0.75, 1, t));
      const colors = profile?.color;
      const color = colors ? particleLinearColor([
        lerp(colors[0][0], colors[1][0], tint), lerp(colors[0][1], colors[1][1], tint), lerp(colors[0][2], colors[1][2], tint),
      ]) : [linearColor(lerp(244, gas ? 231 : 235, tint)), linearColor(lerp(237, gas ? 215 : 172, tint)),
        linearColor(lerp(gas ? 162 : 208, gas ? 160 : 95, tint))] as const;
      glows.push({
        position: [x, y, birthZ + rise],
        kind: gas ? 'incendiaryGas' : 'incendiaryFlame', width: gas ? 0.7 * radius : radius, height: 2 * radius,
        intensity: clamp01(alpha),
        seed: MathUtils.degToRad(lerp(-24, 24, clamp01(born))), time: age, cover: gas ? 1 : 0.5,
        color,
        fireFrame: fireFrameAt(sequence, profile?.frameCurve ? particleCurve(profile.frameCurve, t) : fireCurve(gas ? gasFrames : flameFrames, t)),
      });
    }
  }
}
