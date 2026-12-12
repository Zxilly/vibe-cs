import {
  AdditiveBlending, CatmullRomCurve3, Color, Group, MathUtils, Mesh, MeshBasicMaterial,
  SphereGeometry, Sprite, SpriteMaterial, Vector3,
} from 'three';
import { Line2 } from 'three/addons/lines/Line2.js';
import { LineGeometry } from 'three/addons/lines/LineGeometry.js';
import { LineMaterial } from 'three/addons/lines/LineMaterial.js';
import type { SandboxBomb, SandboxGrenade, SandboxSmoke, SandboxTracer, Vec3 } from '../types/sandbox';
import type { MapTransform } from './coords';
import { ring, TEAM } from './Operator';
import { paintedTexture } from './resources';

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
  private readonly beam = ribbon(1, 2);
  private readonly point = new Vector3();

  constructor() {
    super();
    this.add(this.beam);
  }

  sync(tracer: SandboxTracer, transform: MapTransform, opacity: number) {
    const { instanceStart, instanceEnd } = this.beam.geometry.attributes;
    const start = transform.source2ToSandbox(tracer.start, this.point);
    instanceStart.setXYZ(0, start.x, start.y, start.z);
    const end = transform.source2ToSandbox(tracer.end, this.point);
    instanceEnd.setXYZ(0, end.x, end.y, end.z);
    instanceStart.needsUpdate = true;
    this.beam.material.color.set(TEAM[tracer.team]).lerp(white, 0.45).multiplyScalar(4);
    this.beam.material.opacity = opacity;
  }
}

const white = new Color(0xffffff);

export function puffMaterial() {
  const map = paintedTexture(128, 128, (ctx) => {
    const gradient = ctx.createRadialGradient(64, 64, 0, 64, 64, 64);
    gradient.addColorStop(0, '#ffffffff');
    gradient.addColorStop(0.46, '#ffffffbb');
    gradient.addColorStop(1, '#ffffff00');
    ctx.fillStyle = gradient;
    ctx.fillRect(0, 0, 128, 128);
  });
  return new SpriteMaterial({ map, transparent: true, depthWrite: false });
}

export class Smoke extends Group {
  private readonly cloud = puffMaterial();
  private readonly tint = new Color();

  constructor() {
    super();
    for (let i = 0; i < 16; i++) {
      const puff = new Sprite(this.cloud);
      const radius = Math.sqrt(i / 16) * 0.61;
      puff.position.set(Math.cos(i * 2.4) * radius, 0.26 + 0.28 * Math.sin(i * 4), Math.sin(i * 2.4) * radius);
      puff.scale.setScalar(1.28 - radius * 0.5);
      this.add(puff);
    }
  }

  sync(smoke: SandboxSmoke, transform: MapTransform, time: number) {
    transform.source2ToSandbox(smoke.position, this.position);
    this.scale.setScalar(smoke.radius * transform.scale);
    this.rotation.y = time * 0.19;
    this.cloud.color.set(smoke.color ?? '#b4bdc5');
    if (smoke.team) this.cloud.color.lerp(this.tint.set(TEAM[smoke.team]), 0.13);
    this.cloud.opacity = MathUtils.clamp(smoke.opacity, 0, 1) * 0.52;
  }
}

export class Fire extends Group {
  constructor() {
    super();
    const flame = puffMaterial();
    flame.blending = AdditiveBlending;
    flame.color.setRGB(2.5, 0.28, 0.018);
    const core = flame.clone();
    core.color.setRGB(3, 1.2, 0.09);
    for (let i = 0; i < 6; i++) {
      const sprite = new Sprite(i === 0 ? core : flame);
      sprite.position.set(Math.sin(i * 2.4) * 21, 10, Math.cos(i * 2.4) * 21);
      this.add(sprite);
    }
  }

  sync(position: Vec3, transform: MapTransform, time: number) {
    transform.source2ToSandbox(position, this.position);
    this.scale.setScalar(transform.scale);
    this.children.forEach((sprite, i) => {
      const phase = time * (13 + i) + position.x + i * 7;
      const h = 66 + Math.sin(phase) * 17 + Math.cos(phase * 0.79) * 14;
      sprite.scale.set(56, h, 1);
      sprite.position.y = h * 0.36;
    });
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
