import type { SandboxSmoke, SandboxTracer, Vec3 } from '../types/sandbox';

// crates/renderer/src/smoke_gpu/types.rs and shaders/smoke_ray.wgsl.
export const MAX_BLASTS = 5;
export const MAX_BULLETS = 16;
export const BULLET_RADIUS = 20;
export const HE_RADIUS = 250;
export const CLOUD_LIFT = 0.36;

function smoothstep(lo: number, hi: number, x: number) {
  const t = Math.max(0, Math.min(1, (x - lo) / (hi - lo)));
  return t * t * (3 - 2 * t);
}

// Keep short-lived events in the decoder. A sampled frame has everything it
// needs after a seek, even if playback skipped the tick of the detonation.
export class SmokeInteractions {
  private readonly blasts: { tick: number; position: Vec3 }[] = [];
  private readonly bullets: Pick<SandboxTracer, 'tick' | 'start' | 'end'>[] = [];

  clear() {
    this.blasts.length = this.bullets.length = 0;
  }

  detonate(tick: number, position: Vec3) {
    if (this.blasts.length === MAX_BLASTS) this.blasts.shift();
    this.blasts.push({ tick, position });
  }

  shoot(shot: Pick<SandboxTracer, 'tick' | 'start' | 'end'>) {
    if (this.bullets.length === MAX_BULLETS) this.bullets.shift();
    this.bullets.push(shot);
  }

  apply(cloud: SandboxSmoke, tick: number, rate: number) {
    const { position: p, radius } = cloud;
    const z = p.z + radius * CLOUD_LIFT;
    for (const blast of this.blasts) {
      const age = (tick - blast.tick) / rate;
      if (age < 0 || age >= 7 || blast.tick - cloud.startTick <= 0.4 * rate) continue;
      const b = blast.position;
      if ((b.x - p.x) ** 2 + (b.y - p.y) ** 2 + (b.z - z) ** 2 >= (radius + HE_RADIUS) ** 2) continue;
      (cloud.blasts ??= []).push({
        offset: { x: b.x - p.x, y: b.z - z, z: p.y - b.y },
        flash: HE_RADIUS * (1 - smoothstep(0, 2, age)) ** 128,
        recovery: smoothstep(0.5, 5, age) ** 1.8,
        surface: 1 - smoothstep(0, 7, age),
      });
    }
    for (const { start, end, tick: shot } of this.bullets) {
      const age = (tick - shot) / rate;
      if (age <= 0 || age >= 1) continue;
      // SmokeBulletTunnel::segment_world reaches the receiver after 100 ms
      // and keeps travelling. Reject misses before the fragment loop.
      const ax = start.x - p.x, ay = start.z - z + 10 * age, az = p.y - start.y;
      const dx = (end.x - start.x) * age * 10, dy = (end.z - start.z) * age * 10;
      const dz = (start.y - end.y) * age * 10;
      const lengthSq = dx * dx + dy * dy + dz * dz;
      if (lengthSq < 1e-4) continue;
      const t = Math.max(0, Math.min(1, -(ax * dx + ay * dy + az * dz) / lengthSq));
      if ((ax + t * dx) ** 2 + (ay + t * dy) ** 2 + (az + t * dz) ** 2 >= (radius + BULLET_RADIUS) ** 2) continue;
      (cloud.bullets ??= []).push({
        offset: { x: ax, y: ay, z: az }, delta: { x: dx, y: dy, z: dz }, age, invLengthSq: 1 / lengthSq,
      });
    }
  }
}
