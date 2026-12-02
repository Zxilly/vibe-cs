import { MathUtils } from 'three';

import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { fireCurve, fireFrameAt, type FireCurveKey, type FireSequence } from './fireSheetAnimation';
import type { GroundFireLayout } from './groundFireLayout';
import type { groundFireOutline } from './groundFireOutline';
import type { FireSheets } from './groundFireSprites';
import type { Point3 } from './sceneMath';
import { clamp01, generator, type Glow, seedOf, smoothstep, TAU } from './utilityParticles';

const { lerp } = MathUtils;
const flameFrames: readonly FireCurveKey[] = [[0, 0, 0.88832], [0.291066, 0.25856, 1.085867], [1, 1, 0.245378]];
const gasFrames: readonly FireCurveKey[] = [[0, 0, 1.583555], [0.321454, 0.50904, 1.085867], [1, 1, 1.394114]];
const forceCurve = (start: number): readonly FireCurveKey[] => [[start, 1, -4.5091], [0.492225, 0.28864, -0.577116], [0.903327, 0, 0.03677]];
const flameForce = forceCurve(0.199674), gasForce = forceCurve(0.193858);
const linearColor = (value: number) => MathUtils.clamp(((value / 255 + 0.055) / 1.055) ** 2.4, 0, 1);
const motionStep = 1 / 64;
const originDamping = 0.8 ** (motionStep * 30);
const fillDamping = 0.95 ** (motionStep * 30);
const trailDamping = 0.99 ** (motionStep * 30);

// BasicMovement advances the previous displacement with exponential drag,
// then adds acceleration * dt². Sum the recurrence so seeks need no history.
function movement(elapsed: number, velocity: number, acceleration: number, damping: number): number {
  const steps = Math.floor(elapsed / motionStep);
  const decay = damping ** steps;
  const sum = (1 - decay) / (1 - damping);
  const terminalStep = acceleration * motionStep ** 2 / (1 - damping);
  const initialStep = velocity * motionStep - terminalStep;
  const partial = elapsed / motionStep - steps;
  return terminalStep * (steps + partial) + initialStep * damping * (sum + decay * partial);
}

// Both continuous emitters start at CP0 at 10/s and reach 5/s after ten
// seconds. The gas ramps up for its first second and fades between 8 and 9.
// Integrate once; any replay tick can then select just its living particles.
function emissionTimes(gas: boolean): number[] {
  const times: number[] = [];
  let total = 0;
  for (let step = 1; step <= 10 * 64; step++) {
    const t = (step - 0.5) / 64;
    total += (10 - t * 0.5) / 64 * (gas ? clamp01(t) * clamp01(9 - t) : 1);
    if (total >= times.length + 1) times.push(step / 64);
  }
  return times;
}
const flameBirths = emissionTimes(false), gasBirths = emissionTimes(true);

/** One center emitter per accepted filltest contact. The parent launches off the
 * contact normal at 100 units/s, then main_center subtracts 75–100 units/s. */
export function incendiaryCenterGlows(
  glows: Glow[], point: Point3, pointSeed: number, age: number, life: number,
  parentRadius: number, sequences: readonly FireSequence[],
): void {
  const seed = (pointSeed + 0.382) % 1;
  const phase = generator(seed)();
  const stop = Math.min(age, life);
  const taper = clamp01(stop - 6);
  const latest = Math.floor(Math.min(stop, 6) + taper * (1 - 0.5 * taper) + phase);
  for (let cycle = latest; cycle >= Math.max(1, latest - 1); cycle--) {
    const emission = cycle - phase;
    const born = emission < 6 ? emission : 7 - Math.sqrt(Math.max(0, 1 - 2 * (emission - 6)));
    const random = generator((seed + cycle * 0.61803398875) % 1);
    const elapsed = age - born;
    const t = elapsed / lerp(0.75, 1.5, random());
    if (t >= 1) continue;
    const sequence = sequences[Math.floor(random() * sequences.length)]!;
    const radius = 1.1 * MathUtils.clamp(parentRadius * 0.75 * lerp(0.6, 1, smoothstep(0, 1, t)), 10, 55);
    const z = point[2] + lerp(-5, 2, random());
    const intensity = lerp(0.392157, 0.588235, random()) * smoothstep(0, lerp(0.1, 0.15, random()), t)
      * (1 - smoothstep(0.5, 1, t));
    const roll = MathUtils.degToRad(lerp(-60, 90, random()));
    const rise = movement(elapsed, 25 * random(), 15, fillDamping);
    glows.push({
      position: [point[0], point[1], z + rise], kind: 'center', width: radius, height: radius * 2,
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
  const seed = (pointSeed + 0.754877666) % 1;
  const cycle = Math.floor(Math.min(age, life * 0.9, 6.5) * 2 + seed);
  const born = (cycle - seed) / 2;
  if (born < 0) return;
  const random = generator((seed + cycle * 0.61803398875) % 1);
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
    intensity: 0.0625 * smoothstep(0, 0.15, t) * (1 - smoothstep(0.9, 1, t)), fireFrame: fireFrameAt(sequence, t),
  });
}

/** The authored trail reads scratch vector 17, which starts five units
 * outward from the contact and accumulates the normal during movement. */
export function incendiaryTrails(
  glows: Glow[], outline: ReturnType<typeof groundFireOutline>, age: number, life: number,
  sequences: readonly FireSequence[], layout: GroundFireLayout,
): void {
  for (const { position, heading, seed } of outline) {
    const latest = Math.floor(Math.min(age, life * 0.9) * 2 + seed);
    if (latest < 1) continue;
    const x = Math.cos(heading), y = Math.sin(heading);
    const reach = 60;
    const landing = layout.groundAt(position, position[0] - reach * x, position[1] - reach * y);
    for (let cycle = latest; cycle >= Math.max(1, latest - 2); cycle--) {
      const elapsed = age - (cycle - seed) / 2;
      const random = generator((seed + cycle * 0.61803398875) % 1);
      const t = elapsed / lerp(0.5, 1.5, random());
      if (t >= 1) continue;
      const sequence = sequences[Math.floor(random() * sequences.length)]!;
      const growth = t / (1 + (1 / 0.85 - 2) * (1 - t));
      const radius = lerp(20, 30, random()) * lerp(0.5, 1, growth);
      const drift = landing === null ? 0 : Math.min(reach, movement(elapsed, 60, 0, trailDamping));
      const floor = MathUtils.lerp(position[2], landing ?? position[2], drift / reach);
      const tip: Point3 = [position[0] - drift * x, position[1] - drift * y, floor + movement(elapsed, 0, 20, trailDamping)];
      const lengthXY = 5 + drift + 0.1 * elapsed / motionStep;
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

/** incendiary_fire01 emits two independent systems at the inferno origin.
 * Its CP3.x controls duration. Fire points only drive the separate filler. */
export function incendiaryFlames(glows: Glow[], record: ReplayProjectileRecord, age: number, life: number, sheets: FireSheets): void {
  const seed = seedOf(record.id);
  for (const gas of [false, true]) {
    const sequences = gas ? sheets.incendiaryGas : sheets.incendiaryFire;
    if (!sequences.length) continue;
    const births = gas ? gasBirths : flameBirths;
    const stop = Math.min(age, 0.9 * life);
    // The small-flame rate settles at 5/s. Gas has already stopped by then.
    const last = births.length + (gas ? 0 : Math.max(0, Math.floor((stop - 10) * 5)));
    const first = !gas && age > 11.5 ? births.length + Math.floor((age - 11.5) * 5) : 0;
    for (let i = first; i < last; i++) {
      const born = births[i] ?? 10 + (i - births.length + 1) / 5;
      if (born > stop) break;
      const elapsed = age - born;
      if (elapsed >= 1.5) continue;
      const random = generator((seed + (i + (gas ? 0.5 : 0)) * 0.61803398875) % 1);
      const lifetime = gas ? lerp(0.75, 1.5, clamp01(born)) : lerp(0.75, 1.35, random());
      const t = elapsed / lifetime;
      if (t >= 1) continue;
      const scale = fireCurve(gas ? gasForce : flameForce, born / life);
      const base = (gas ? lerp(24, 55, clamp01(born / 0.65)) : lerp(28, 45, random())) * lerp(0.35, 1, scale);
      const bias = gas ? 0.75 : 0.8;
      const growth = t / ((1 / bias - 2) * (1 - t) + 1);
      const radius = base * (gas ? lerp(0.8, 1.2, growth) : lerp(0.9, 1.25, growth));
      const azimuth = TAU * random();
      // CreateWithinSphereTransform keeps the radius from a uniform unit ball
      // and projects its normalized direction onto XY via distance bias.
      const reach = Math.cbrt(random()) * lerp(5, 40, clamp01((born - 2) / 6));
      const x = record.position[0] + reach * Math.cos(azimuth), y = record.position[1] + reach * Math.sin(azimuth);
      const floor = sheets.layout.groundAt(record.position, x, y);
      if (floor === null) continue;
      const birthZ = floor + (gas ? 16 : 5) + base * 0.1;
      const initialVelocity = random() * 20;
      // The initializer stores the CP curve in scratch 27 at birth. The force
      // operator uses that stored value throughout this particle's lifetime.
      const rise = movement(elapsed, initialVelocity, 200 * scale, originDamping);
      const sequence = sequences[Math.floor(random() * sequences.length)]!;
      const tint = random();
      const birthAlpha = 2 * (gas ? lerp(0.784314, 0.980392, random()) : lerp(0.470588, 0.588235, random()));
      const alpha = gas && t < 0.5
        ? lerp(1, birthAlpha, smoothstep(0, 0.5, t))
        : birthAlpha * (1 - smoothstep(gas ? 0.5 : 0.75, 1, t));
      glows.push({
        position: [x, y, birthZ + rise],
        kind: gas ? 'incendiaryGas' : 'incendiaryFlame', width: gas ? 0.75 * radius : radius, height: 2 * radius,
        intensity: clamp01(alpha),
        seed: MathUtils.degToRad(lerp(-24, 24, clamp01(born))), time: age, cover: gas ? 1 : 0.5,
        color: [linearColor(lerp(244, gas ? 231 : 235, tint)), linearColor(lerp(237, gas ? 215 : 172, tint)), linearColor(lerp(208, gas ? 202 : 95, tint))],
        fireFrame: fireFrameAt(sequence, fireCurve(gas ? gasFrames : flameFrames, t)),
      });
    }
  }
}
