import { MathUtils } from 'three';

import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { fireCurve, fireFrameAt, type FireCurveKey } from './fireSheetAnimation';
import type { FireSheets } from './groundFireSprites';
import { clamp01, generator, type Glow, seedOf, smoothstep, TAU } from './utilityParticles';

const { lerp } = MathUtils;
const flameFrames: readonly FireCurveKey[] = [[0, 0, 0.88832], [0.291066, 0.25856, 1.085867], [1, 1, 0.245378]];
const gasFrames: readonly FireCurveKey[] = [[0, 0, 1.583555], [0.321454, 0.50904, 1.085867], [1, 1, 1.394114]];
const forceCurve = (start: number): readonly FireCurveKey[] => [[start, 1, -4.5091], [0.492225, 0.28864, -0.577116], [0.903327, 0, 0.03677]];
const flameForce = forceCurve(0.199674), gasForce = forceCurve(0.193858);
const drag = -30 * Math.log(0.8);
const linearColor = (value: number) => MathUtils.clamp(((value / 255 + 0.055) / 1.055) ** 2.4, 0, 1);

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
      const initialVelocity = random() * 20;
      const response = -Math.expm1(-drag * elapsed) / drag;
      const rise = initialVelocity * response + 200 * scale / drag * (elapsed - response);
      const seqId = Math.floor(random() * 8);
      const sequence = sequences.find(({ id }) => id === seqId) ?? sequences[0]!;
      const tint = random();
      glows.push({
        position: [x, y, floor + (gas ? 16 : 5) + base * 0.1 + rise],
        kind: gas ? 'incendiaryGas' : 'incendiaryFlame', width: radius, height: 2 * radius,
        intensity: Math.min(1, 2 * (gas ? lerp(0.784314, 0.980392, random()) : lerp(0.470588, 0.588235, random())))
          * (1 - smoothstep(gas ? 0.5 : 0.75, 1, t)),
        seed: MathUtils.degToRad(lerp(-24, 24, clamp01(born))), time: age, cover: gas ? 1 : 0.5,
        color: [linearColor(lerp(244, gas ? 231 : 235, tint)), linearColor(lerp(237, gas ? 215 : 172, tint)), linearColor(lerp(208, gas ? 202 : 95, tint))],
        fireFrame: fireFrameAt(sequence, fireCurve(gas ? gasFrames : flameFrames, t)),
      });
    }
  }
}
