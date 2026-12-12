import {
  AdditiveBlending, CatmullRomCurve3, Group, InstancedMesh, MathUtils, Mesh, MeshBasicMaterial,
  PlaneGeometry, ShaderMaterial, SphereGeometry, Vector3,
} from 'three';
import { Line2 } from 'three/addons/lines/Line2.js';
import { LineGeometry } from 'three/addons/lines/LineGeometry.js';
import { LineMaterial } from 'three/addons/lines/LineMaterial.js';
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
  const line = new Line2(geometry, new LineMaterial({ linewidth, transparent: true, depthWrite: false }));
  line.frustumCulled = false;
  return line;
}

const SEGMENTS = 80;

export class Grenade extends Group {
  private readonly trail = ribbon(SEGMENTS, 2.2);
  private readonly dot = bead(18);
  private readonly curve = new CatmullRomCurve3();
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
    const points = this.curve.points;
    for (let i = 0; i < trail.length; i++) points[i] = transform.source2ToSandbox(trail[i], points[i]);
    points.length = trail.length;
    if (!points[points.length - 1].equals(this.dot.position)) points.push(this.dot.position.clone());
    if (points.length < 2) {
      this.trail.visible = false;
      return;
    }
    const { instanceStart, instanceEnd } = this.trail.geometry.attributes;
    for (let i = 0; i <= SEGMENTS; i++) {
      const { x, y, z } = this.curve.getPoint(i / SEGMENTS, this.sample);
      if (i < SEGMENTS) instanceStart.setXYZ(i, x, y, z);
      if (i > 0) instanceEnd.setXYZ(i - 1, x, y, z);
    }
    instanceStart.needsUpdate = true;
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
  private readonly clock = { value: 0 };

  constructor() {
    super();
    const particles = new InstancedMesh(new PlaneGeometry(1, 1), new ShaderMaterial({
      uniforms: { clock: this.clock }, transparent: true, blending: AdditiveBlending, depthWrite: false,
      vertexShader: `
        uniform float clock;
        varying vec2 v;
        varying float phase, layer;
        void main() {
          layer = float(gl_InstanceID);
          float angle = layer * 2.39996;
          phase = fract(clock * (.9 + .04 * layer) + angle);
          vec2 radial = vec2(cos(angle), sin(angle));
          vec3 p = vec3(0.);
          float scale = length(modelMatrix[0].xyz);
          v = position.xy * 2.;
          if (layer == 0.) {
            p = vec3(v.x * 55., 1., v.y * 55.);
            gl_Position = projectionMatrix * modelViewMatrix * vec4(p, 1.);
            return;
          }
          bool ember = layer > 6.;
          p.xz = radial * (ember ? 17. + phase * 14. : 14.);
          p.x += sin(clock * 6. + angle) * phase * 5.;
          p.y = ember ? phase * 95. : 13. + phase * 27.;
          vec2 size = ember ? vec2(1.1, 2.) : vec2(16., 33.) * (1.3 - .65 * phase);
          vec4 center = modelViewMatrix * vec4(p, 1.);
          center.xy += v * size * scale;
          gl_Position = projectionMatrix * center;
        }`,
      fragmentShader: `
        uniform float clock;
        varying vec2 v;
        varying float phase, layer;
        void main() {
          vec3 warm = vec3(2.4, .36, .025);
          float fade = sin(phase * 3.141593);
          if (layer == 0.) {
            float pool = max(0., 1. - length(v));
            gl_FragColor = vec4(warm, pool * pool * (.34 + .06 * sin(clock * 25.)));
          } else if (layer > 6.) {
            gl_FragColor = vec4(5., 1.6, .16, fade * (1. - smoothstep(.2, 1., length(v))));
          } else {
            vec2 q = v;
            q.x += .19 * sin(7. * v.y - clock * 13. + layer) * (v.y + 1.);
            q.x *= 1.35 + .7 * v.y;
            float r = length(q);
            float core = 1. - smoothstep(.05, .55, r + .2 * v.y);
            gl_FragColor = vec4(mix(warm, vec3(4., 2.2, .55), core),
              fade * (1. - smoothstep(.15, 1., r)) * .58);
          }
        }`,
    }), 14);
    particles.frustumCulled = false;
    this.add(particles);
  }

  sync(position: Vec3, transform: MapTransform, time: number) {
    transform.source2ToSandbox(position, this.position);
    this.scale.setScalar(transform.scale);
    this.clock.value = time + Math.sin(position.x + position.y) * 11;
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
