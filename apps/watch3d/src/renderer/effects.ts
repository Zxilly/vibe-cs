import {
  AdditiveBlending, Group, InstancedMesh, Line2NodeMaterial, MathUtils, Mesh,
  MeshBasicMaterial, MeshBasicNodeMaterial, PlaneGeometry, SphereGeometry, Vector3,
} from 'three/webgpu';
import {
  Fn, cameraProjectionMatrix, cos, float, fract, instanceIndex, length, max, mix,
  modelViewMatrix, modelWorldMatrix, positionLocal, select, sin, smoothstep, uniform,
  varying, vec2, vec3, vec4,
} from 'three/tsl';
import { Line2 } from 'three/addons/lines/webgpu/Line2.js';
import { LineGeometry } from 'three/addons/lines/LineGeometry.js';
import { GRENADE_TRAIL_SAMPLES } from '../types/sandbox';
import type { SandboxBomb, SandboxGrenade, SandboxTracer, Vec3 } from '../types/sandbox';
import type { MapTransform } from './coords';
import { ring } from './Operator';
export { Smoke } from './Smoke';

const colors = { smoke: 0xffffff, he: 0xff3026, flash: 0xffed47, molotov: 0xff7215,
  incendiary: 0xff7215, decoy: 0x54f8c6 };

function bead(radius: number) {
  return new Mesh(new SphereGeometry(radius, 12, 8), new MeshBasicMaterial());
}

// LineGeometry stores consecutive segments in a shared interleaved buffer.
function ribbon(segments: number, linewidth: number) {
  const geometry = new LineGeometry().setPositions(new Float32Array((segments + 1) * 3));
  const line = new Line2(geometry, new Line2NodeMaterial({ linewidth, transparent: true, depthWrite: false }));
  line.frustumCulled = false;
  return line;
}

export class Grenade extends Group {
  private readonly trail = ribbon(GRENADE_TRAIL_SAMPLES, 2.2);
  private readonly dot = bead(18);
  private readonly previous = new Vector3();
  private readonly sample = new Vector3();

  constructor() {
    super();
    this.add(this.trail, this.dot);
  }

  sync(grenade: SandboxGrenade, transform: MapTransform) {
    const { trail = [], position, type, detonated } = grenade;
    this.dot.visible = !detonated;
    this.dot.scale.setScalar(transform.scale);
    this.dot.material.color.set(colors[type]).multiplyScalar(3);
    transform.source2ToSandbox(position, this.dot.position);
    this.trail.visible = trail.length > 0;
    if (!this.trail.visible) return;
    this.trail.material.color.set(colors[type]).multiplyScalar(1.7);
    this.trail.material.opacity = detonated ? 0.4 : 0.92;
    // Keep the recorded bounce points and append only the interpolated head.
    // Splines overshoot hard corners and can cross a floor or wall.
    const { instanceStart, instanceEnd } = this.trail.geometry.attributes;
    const prev = transform.source2ToSandbox(trail[0], this.previous);
    let count = 0;
    for (let i = 1; i <= trail.length; i++) {
      const next = i === trail.length ? this.dot.position : transform.source2ToSandbox(trail[i], this.sample);
      if (prev.equals(next)) continue;
      instanceStart.setXYZ(count, prev.x, prev.y, prev.z);
      instanceEnd.setXYZ(count, next.x, next.y, next.z);
      prev.copy(next);
      count++;
    }
    this.trail.visible = count > 0;
    this.trail.geometry.instanceCount = count;
    if (count) instanceStart.needsUpdate = true;
  }
}

export class Tracer extends Group {
  private readonly core = ribbon(1, 1.45);
  private readonly glow = ribbon(1, 5);
  private readonly start = new Vector3();
  private readonly end = new Vector3();

  constructor() {
    super();
    this.core.material.color.setRGB(4, 2.5, 1.2);
    this.glow.material.color.setRGB(2.4, .72, .17);
    this.core.material.blending = this.glow.material.blending = AdditiveBlending;
    this.add(this.glow, this.core);
  }

  sync(tracer: SandboxTracer, transform: MapTransform, age: number, duration: number) {
    // fx_gpu/tracers.rs: stagger the head and tail, then fade in the last quarter.
    const tail = MathUtils.smoothstep(age, .042, duration);
    const head = Math.max(.025, MathUtils.smoothstep(age, 0, duration - .028));
    const a = transform.source2ToSandbox(tracer.start, this.start);
    const b = transform.source2ToSandbox(tracer.end, this.end);
    b.sub(a);
    for (const beam of [this.core, this.glow]) {
      const { instanceStart, instanceEnd } = beam.geometry.attributes;
      instanceStart.setXYZ(0, a.x + b.x * tail, a.y + b.y * tail, a.z + b.z * tail);
      instanceEnd.setXYZ(0, a.x + b.x * head, a.y + b.y * head, a.z + b.z * head);
      instanceStart.needsUpdate = true;
      beam.material.opacity = (1 - (age / duration) ** 4) * (beam === this.core ? 1 : .24);
    }
  }
}

// One draw per burning cell. As in fire_gpu, emit an origin glow and stagger
// rising layers by a stable phase. Quads stay visible from directly overhead.
export class Fire extends Group {
  private readonly uClock = uniform(0);

  constructor() {
    super();
    const uClock = this.uClock;
    const layer = float(instanceIndex);
    const angle = layer.mul(2.39996);
    const phase = fract(uClock.mul(layer.mul(0.04).add(0.9)).add(angle));
    const vCoord = positionLocal.xy.mul(2);

    const vUv = varying(vCoord, 'vFireUv');
    const vPhase = varying(phase, 'vFirePhase');
    const vLayer = varying(layer, 'vFireLayer');

    const vertexNode = Fn(() => {
      const radial = vec2(cos(angle), sin(angle));
      const scale = length(modelWorldMatrix.mul(vec4(1, 0, 0, 0)).xyz);
      const isGround = layer.lessThan(0.5);
      const isEmber = layer.greaterThan(6.5);

      const groundPos = vec3(vCoord.x.mul(55), float(1), vCoord.y.mul(55));
      const groundClip = cameraProjectionMatrix.mul(modelViewMatrix).mul(vec4(groundPos, 1));

      const radDist = select(isEmber, phase.mul(14).add(17), float(14));
      const px = radial.x.mul(radDist).add(sin(uClock.mul(6).add(angle)).mul(phase).mul(5));
      const py = select(isEmber, phase.mul(95), phase.mul(27).add(13));
      const pz = radial.y.mul(radDist);
      const sz = select(isEmber, vec2(1.1, 2), vec2(16, 33).mul(float(1.3).sub(phase.mul(0.65))));
      const center = modelViewMatrix.mul(vec4(px, py, pz, 1)).toVar();
      center.xy.addAssign(vCoord.mul(sz).mul(scale));
      const flameClip = cameraProjectionMatrix.mul(center);

      return select(isGround, groundClip, flameClip);
    })();

    const fireOut = Fn(() => {
      const warm = vec3(2.4, 0.36, 0.025);
      const fade = sin(vPhase.mul(3.141593));

      const pool = max(float(0), float(1).sub(length(vUv)));
      const groundOut = vec4(warm, pool.mul(pool).mul(sin(uClock.mul(25)).mul(0.06).add(0.34)));

      const emberOut = vec4(vec3(5, 1.6, 0.16), fade.mul(float(1).sub(smoothstep(0.2, 1, length(vUv)))));

      const qx = vUv.x
        .add(sin(vUv.y.mul(7).sub(uClock.mul(13)).add(vLayer)).mul(vUv.y.add(1)).mul(0.19))
        .mul(vUv.y.mul(0.7).add(1.35));
      const q = vec2(qx, vUv.y);
      const r = length(q);
      const core = float(1).sub(smoothstep(0.05, 0.55, r.add(vUv.y.mul(0.2))));
      const flameOut = vec4(
        mix(warm, vec3(4, 2.2, 0.55), core),
        fade.mul(float(1).sub(smoothstep(0.15, 1, r))).mul(0.58),
      );

      return select(vLayer.lessThan(0.5), groundOut, select(vLayer.greaterThan(6.5), emberOut, flameOut));
    })();

    const mat = new MeshBasicNodeMaterial();
    mat.transparent = true;
    mat.blending = AdditiveBlending;
    mat.depthWrite = false;
    mat.vertexNode = vertexNode;
    mat.colorNode = fireOut.rgb;
    mat.opacityNode = fireOut.a;

    const particles = new InstancedMesh(new PlaneGeometry(1, 1), mat, 14);
    particles.frustumCulled = false;
    this.add(particles);
  }

  sync(position: Vec3, transform: MapTransform, time: number) {
    transform.source2ToSandbox(position, this.position);
    this.scale.setScalar(transform.scale);
    this.uClock.value = time + Math.sin(position.x + position.y) * 11;
  }
}

export class Beacon extends Group {
  private readonly light = bead(20);
  private readonly countdown = ring(82, 91);
  private readonly wave = ring(48, 54);

  constructor() {
    super();
    this.light.position.y = 23;
    this.add(this.light, this.countdown, this.wave);
  }

  sync(bomb: SandboxBomb | null, transform: MapTransform, time: number, tick: number, rate: number) {
    this.visible = bomb?.state === 'planted' || bomb?.state === 'dropped';
    if (!bomb || !this.visible) return;
    transform.source2ToSandbox(bomb.position, this.position);
    this.scale.setScalar(transform.scale);
    const planted = bomb.state === 'planted';
    const remaining = bomb.fuseTimeRemainingSec ?? 40;
    const duration = bomb.plantedAtTick == null ? 40 : remaining + (tick - bomb.plantedAtTick) / rate;
    const fraction = MathUtils.clamp(remaining / Math.max(duration, 0.01), 0, 1);
    const phase = (time * (remaining < 10 ? 3 : 1.35)) % 1;
    this.light.material.color.set(planted ? 0xff2914 : 0xffac22).multiplyScalar(2 + 4 * (1 - phase));
    this.wave.visible = this.countdown.visible = planted;
    this.wave.material.color.setRGB(3, 0.37, 0.025);
    this.wave.material.opacity = 1 - phase;
    this.wave.scale.setScalar(1 + phase * 2);
    this.countdown.material.color.set(bomb.isBeingDefused ? 0x56ffcd : 0xff5533).multiplyScalar(2);
    this.countdown.geometry.setDrawRange(0, 6 * Math.ceil(fraction * 64));
    this.countdown.scale.setScalar(2 - fraction);
  }
}
