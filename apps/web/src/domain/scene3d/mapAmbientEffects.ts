import {
  Box3, BufferGeometry, Color, DoubleSide, Euler, Float32BufferAttribute, GLSL3, Group,
  InstancedBufferAttribute, InstancedMesh, Mesh, RawShaderMaterial, Sphere, Vector2, Vector3, Vector4,
} from 'three';

import { sourcePoint, type Point3 } from './sceneMath';
import { generator, seedOf, TAU } from './utilityParticles';

export type MapParticleKind = 'rain' | 'waterfall' | 'steam' | 'dust_motes' | 'dust_fog' | 'paper_devil' | 'other';

/** Decoded VENTS and VPCF fields. Spatial fields are in Source coordinates. */
export interface MapParticleEmitter {
  readonly position: Point3;
  readonly angles: Point3;
  readonly effect_name: string;
  readonly kind: MapParticleKind;
  readonly bounds: readonly [Point3, Point3] | null;
  readonly scale: Point3;
  readonly tint: Point3;
  readonly start_active: boolean;
  readonly velocity: Point3 | null;
  readonly texture: string | null;
  readonly snapshot: string | null;
}

export interface MapRopeSegment {
  readonly start: Point3;
  readonly end: Point3;
  readonly slack: number;
  readonly width: number;
  readonly radius_scales: readonly [readonly [number, number], readonly [number, number]];
  readonly color: Point3;
  readonly node_colors: readonly [Point3, Point3];
  readonly material: string | null;
  readonly subdivisions: number;
}

export interface MapWind {
  readonly direction: Point3;
  readonly min_speed: number;
  readonly max_speed: number;
  readonly gust_interval: readonly [number, number];
  readonly gust_speed: readonly [number, number];
  readonly gust_duration: number;
}

export interface MapAmbientBundle {
  readonly emitters: readonly MapParticleEmitter[];
  readonly ropes: readonly MapRopeSegment[];
  readonly wind: MapWind | null;
}

const toRadians = Math.PI / 180;
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const WIRE_COLOR = new Color('#2a2c30');
const WIRE_RADIUS = [0.35, 0.65] as const;
const WIRE_HALF_PIXELS = 0.65;
const RAIN_VOLUME = 0;
const RAIN_DRIP = 1;
const WATER_FOAM = 2;
const WATER_SPRAY = 3;
const STEAM = 4;
const DUST_MOTES = 5;
const DUST_FOG = 6;
const PAPER = 7;

/** Fit a catenary to a span in Three coordinates using its arc length. */
export function ropeCatenary(horizontal: number, rise: number, slack: number) {
  if (horizontal < 0.01 || slack <= 0) return { q: 0, offset: 0, scale: 0 };
  const chord = Math.hypot(horizontal, rise);
  // The authored slack is a spring parameter. Map it to added arc length for
  // an analytic cable. Limit excess length on near-vertical drops.
  const arc = chord + horizontal * Math.min(slack, 3) * 0.014;
  const ratio = Math.sqrt((arc - rise) * (arc + rise)) / horizontal;
  let low = 0;
  let high = 8;
  for (let step = 0; step < 24; step++) {
    const q = (low + high) * 0.5;
    if (Math.sinh(q) / q < ratio) low = q;
    else high = q;
  }
  const q = (low + high) * 0.5;
  return { q, offset: Math.atanh(rise / arc), scale: horizontal / (2 * q) };
}

/** Evaluate gusts directly from replay time. Adjacent gusts alternate delays. */
export function sampleMapWind(wind: MapWind | null, seconds: number): number {
  if (wind === null) return 0;
  const [short, long] = wind.gust_interval;
  const duration = wind.gust_duration;
  const period = Math.max(0.01, short + long + 2 * duration);
  const phase = seconds - Math.floor(seconds / period) * period;
  const gustTime = phase < short + duration ? phase - short : phase - short - duration - long;
  const base = lerp(wind.min_speed, wind.max_speed, 0.5 + 0.5 * Math.sin(seconds * 0.49));
  if (duration <= 0 || gustTime <= 0 || gustTime >= duration) return base;
  const peak = lerp(wind.gust_speed[0], wind.gust_speed[1], 0.5 + 0.5 * Math.sin(Math.floor(seconds / period) * 2.39996));
  return lerp(base, peak, Math.sin(Math.PI * gustTime / duration) ** 2);
}

const ropeVertex = `
precision highp float;
uniform mat4 modelViewMatrix;
uniform mat4 projectionMatrix;
uniform float seconds;
uniform float windSpeed;
uniform vec3 windDirection;
uniform vec2 viewportSize;
in vec3 position;
in vec3 span;
in vec4 curve;
in vec4 cable;
in vec4 cableColor;
out vec4 litColor;
out vec2 ribbon;
out float distanceToCamera;
void main() {
  float t = curve.x;
  float q = curve.y;
  float offset = curve.z;
  vec3 p = position;
  vec3 tangent = span;
  float horizontal = length(span.xz);
  if (q > 0.0) {
    p.y += 2.0 * curve.w * (sinh(q * t) * sinh(offset + q * (t - 1.0)) - t * sinh(q) * sinh(offset));
    tangent.y = horizontal * sinh(offset + q * (2.0 * t - 1.0));
  }
  vec3 across = horizontal > 0.001 ? vec3(-span.z, 0.0, span.x) / horizontal : vec3(1.0, 0.0, 0.0);
  float gust = dot(across, windDirection) * cable.z * clamp(windSpeed * 0.025, 0.0, 2.0);
  float sway = gust * (0.60 + 0.40 * sin(seconds * 1.52 + cable.w));
  p += across * (sway * 4.0 * t * (1.0 - t));
  tangent += across * (sway * 4.0 * (1.0 - 2.0 * t));
  vec3 along = normalize(tangent);
  vec3 up = normalize(cross(along, across));
  vec3 side = cross(up, along);
  vec4 view = modelViewMatrix * vec4(p, 1.0);
  vec4 centre = projectionMatrix * view;
  vec4 axis = projectionMatrix * vec4(mat3(modelViewMatrix) * along, 0.0);
  vec2 direction = (axis.xy * centre.w - centre.xy * axis.w) * viewportSize;
  vec2 perpendicular = vec2(-direction.y, direction.x) * inversesqrt(max(dot(direction, direction), 1e-10));
  vec3 crossView = normalize(cross(mat3(modelViewMatrix) * along, normalize(view.xyz)));
  float halfWidth = length(vec2(
    dot(crossView, mat3(modelViewMatrix) * side) * cable.x,
    dot(crossView, mat3(modelViewMatrix) * up) * cable.y
  ));
  float radiusPx = halfWidth * projectionMatrix[1][1] * 0.5 * viewportSize.y / max(centre.w, 0.01);
  if (cableColor.a > 0.5) radiusPx = min(radiusPx, ${WIRE_HALF_PIXELS});
  float outer = radiusPx + 0.65;
  ribbon = vec2(sign(cable.x) * outer, radiusPx);
  litColor = cableColor;
  distanceToCamera = -view.z;
  centre.xy += perpendicular * (2.0 * ribbon.x * centre.w) / viewportSize;
  gl_Position = centre;
}
`;

const ropeFragment = `
precision highp float;
in vec4 litColor;
in vec2 ribbon;
in float distanceToCamera;
out vec4 color;
void main() {
  // Integrate the stripe across one pixel, including subpixel wires.
  float x = ribbon.x;
  float radius = ribbon.y;
  float coverage = clamp(radius - x + 0.5, 0.0, 1.0) - clamp(-radius - x + 0.5, 0.0, 1.0);
  float opacity = mix(1.0, mix(0.86, 0.58, smoothstep(350.0, 2200.0, distanceToCamera)), litColor.a);
  if (coverage < 0.002) discard;
  color = vec4(litColor.rgb, coverage * opacity);
}
`;

function ropeGeometry(ropes: readonly MapRopeSegment[]): BufferGeometry {
  const position: number[] = [];
  const span: number[] = [];
  const curve: number[] = [];
  const cable: number[] = [];
  const cableColor: number[] = [];
  const indices: number[] = [];
  const bounds = new Box3();
  for (const rope of ropes) {
    const from = sourcePoint(rope.start);
    const to = sourcePoint(rope.end);
    const delta = new Vector3(...to).sub(new Vector3(...from));
    const length = delta.length();
    if (length < 0.001) continue;
    const { q, offset, scale } = ropeCatenary(Math.hypot(delta.x, delta.z), delta.y, rope.slack);
    const subdivisions = Math.max(1, Math.min(64, rope.subdivisions));
    const phase = seedOf(`${from}/${to}`) * TAU;
    const sway = Math.min(8, length * 0.018) * Math.min(1, rope.slack);
    const radius = rope.width * 0.5;
    const wire = rope.material?.includes('csgo_placeholder_cable.vmat') === true;
    const calibre = (value: number) => wire ? Math.max(WIRE_RADIUS[0], Math.min(WIRE_RADIUS[1], value * 0.85)) : value;
    const maxRadius = calibre(radius * Math.max(...rope.radius_scales[0], ...rope.radius_scales[1]));
    const base = position.length / 3;
    const tint = new Color().setRGB(...rope.color).convertSRGBToLinear().multiply(wire ? WIRE_COLOR : new Color(0.15, 0.15, 0.15));
    const fromColor = new Color().setRGB(...rope.node_colors[0]).convertSRGBToLinear().multiply(tint);
    const toColor = new Color().setRGB(...rope.node_colors[1]).convertSRGBToLinear().multiply(tint);
    const color = new Color();
    for (let segment = 0; segment <= subdivisions; segment++) {
      const t = segment / subdivisions;
      const x = lerp(from[0], to[0], t);
      const y = lerp(from[1], to[1], t);
      const z = lerp(from[2], to[2], t);
      const width = calibre(radius * lerp(rope.radius_scales[0][0], rope.radius_scales[1][0], t));
      const height = calibre(radius * lerp(rope.radius_scales[0][1], rope.radius_scales[1][1], t));
      color.lerpColors(fromColor, toColor, t);
      for (const edge of [1, -1]) {
        position.push(x, y, z);
        span.push(delta.x, delta.y, delta.z);
        curve.push(t, q, offset, scale);
        cable.push(width * edge, height, sway, phase);
        cableColor.push(color.r, color.g, color.b, Number(wire));
      }
      if (segment === subdivisions) break;
      const row = base + segment * 2;
      indices.push(row, row + 1, row + 2, row + 1, row + 3, row + 2);
    }
    // An envelope for the shader displacement, independent of replay time.
    const padding = 2 * sway + Math.SQRT2 * maxRadius;
    const bottom = q > 0 ? scale * (1 - Math.cosh(offset - q)) + from[1] : Math.min(from[1], to[1]);
    bounds.expandByPoint(new Vector3(Math.min(from[0], to[0]) - padding, Math.min(bottom, from[1], to[1]) - padding,
      Math.min(from[2], to[2]) - padding));
    bounds.expandByPoint(new Vector3(Math.max(from[0], to[0]) + padding, Math.max(from[1], to[1]) + padding,
      Math.max(from[2], to[2]) + padding));
  }
  const geometry = new BufferGeometry().setIndex(indices)
    .setAttribute('position', new Float32BufferAttribute(position, 3))
    .setAttribute('span', new Float32BufferAttribute(span, 3))
    .setAttribute('curve', new Float32BufferAttribute(curve, 4))
    .setAttribute('cable', new Float32BufferAttribute(cable, 4))
    .setAttribute('cableColor', new Float32BufferAttribute(cableColor, 4));
  geometry.boundingSphere = bounds.getBoundingSphere(new Sphere());
  return geometry;
}

const particleVertex = `
precision highp float;
uniform mat4 modelViewMatrix;
uniform mat4 projectionMatrix;
uniform float seconds;
uniform float windSpeed;
uniform vec3 windDirection;
in vec3 position;
in vec4 sourceMode;
in vec4 speedLife;
in vec4 shapeSeed;
in vec4 tint;
in vec3 rainHalfSize;
out vec2 corner;
out vec4 rgba;
flat out int mode;
void main() {
  mode = int(sourceMode.w);
  float life = speedLife.w;
  float seed = shapeSeed.w;
  float phase = fract(seconds / life + seed);
  float age = life * phase;
  vec3 p = sourceMode.xyz;
  vec3 velocity = speedLife.xyz;
  vec2 halfSize = shapeSeed.xy;
  float opacity = tint.a * smoothstep(0.0, 0.12, phase) * (1.0 - smoothstep(0.48, 1.0, phase));
  float angle = seed * 6.2831853;
  vec3 wind = windDirection * windSpeed;
  if (mode == ${RAIN_VOLUME}) {
    // Intersect the authored rain box with a camera-local sheet.
    vec3 camera = -transpose(mat3(modelViewMatrix)) * modelViewMatrix[3].xyz;
    camera /= dot(modelViewMatrix[0].xyz, modelViewMatrix[0].xyz);
    vec3 low = max(p - rainHalfSize, camera - vec3(128.0, 144.0, 128.0));
    vec3 high = min(p + rainHalfSize, camera + vec3(128.0, 144.0, 128.0));
    vec3 extent = high - low;
    if (any(lessThanEqual(extent, vec3(0.0)))) {
      gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
      return;
    }
    velocity += 0.35 * wind;
    vec2 lane = fract(vec2(seed * 73.09, seed * 191.71) + age * velocity.xz / max(extent.xz, vec2(1.0)));
    p = mix(low, high, vec3(lane.x, 1.0 - phase, lane.y));
    // Keep the streak inside the vertical span near the bottom/top.
    halfSize.y *= smoothstep(0.0, 0.045, min(phase, 1.0 - phase));
  } else {
    p += age * velocity;
    if (mode == ${WATER_SPRAY}) p.y -= 44.0 * age * age;
    if (mode == ${WATER_FOAM} || mode == ${STEAM} || mode == ${DUST_FOG}) {
      halfSize *= 0.65 + 1.15 * phase;
      p += wind * (0.13 * age);
    }
    if (mode == ${STEAM} || mode == ${DUST_MOTES} || mode == ${PAPER}) {
      float swing = seconds * shapeSeed.z + angle;
      p.xz += vec2(sin(swing), cos(swing * 0.87)) * (mode == ${PAPER} ? 10.0 : 4.0) * phase;
      angle += mode == ${PAPER} ? sin(swing) * 1.9 : phase * 0.5;
    }
  }
  vec4 view = modelViewMatrix * vec4(p, 1.0);
  float distanceLimit = mode <= ${RAIN_DRIP} ? 480.0 : 950.0;
  opacity *= 1.0 - smoothstep(0.7 * distanceLimit, distanceLimit, -view.z);
  if (opacity < 0.002 || view.z > -0.02) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  if (mode <= ${RAIN_DRIP}) {
    vec2 along = (mat3(modelViewMatrix) * velocity).xy;
    along = dot(along, along) > 0.001 ? normalize(along) : vec2(0.0, -1.0);
    view.xy += along * (position.y * halfSize.y) + vec2(along.y, -along.x) * (position.x * halfSize.x);
  } else if (mode == ${WATER_FOAM}) {
    view.xyz += mat3(modelViewMatrix) * vec3(position.x * halfSize.x, 0.0, position.y * halfSize.y);
  } else {
    float c = cos(angle), s = sin(angle);
    view.xy += mat2(c, s, -s, c) * (position.xy * halfSize);
  }
  corner = position.xy;
  rgba = vec4(tint.rgb, opacity);
  gl_Position = projectionMatrix * view;
}
`;

const particleFragment = `
precision mediump float;
in vec2 corner;
in vec4 rgba;
flat in int mode;
out vec4 color;
void main() {
  float falloff;
  if (mode <= ${RAIN_DRIP}) {
    falloff = (1.0 - abs(corner.x)) * (1.0 - abs(corner.y));
  } else if (mode == ${PAPER}) {
    falloff = smoothstep(0.15, 0.55, 1.0 - max(abs(corner.x + 0.2 * corner.y), abs(corner.y)));
  } else {
    float oval = max(0.0, 1.0 - dot(corner, corner));
    falloff = oval * oval;
    if (mode == ${STEAM} || mode == ${WATER_FOAM} || mode == ${DUST_FOG}) {
      falloff *= 0.72 + 0.28 * sin(8.0 * corner.y + 4.0 * corner.x) * cos(7.0 * corner.x);
    }
  }
  float alpha = rgba.a * falloff;
  if (alpha < 0.002) discard;
  color = vec4(rgba.rgb, alpha);
}
`;

interface ParticleProfile {
  readonly mode: number;
  readonly count: number;
  readonly extent: Point3;
  readonly velocity: Point3;
  readonly size: readonly [number, number];
  readonly life: number;
  readonly color: Point3;
  readonly opacity: number;
}

const rainVolume: ParticleProfile = { mode: RAIN_VOLUME, count: 110, extent: [70, 70, 70],
  velocity: [25, 25, -300], size: [0.25, 7], life: 0.50, color: [0.72, 0.81, 0.92], opacity: 0.24 };
const rainDrip: ParticleProfile = { mode: RAIN_DRIP, count: 6, extent: [10, 4, 3],
  velocity: [0, 0, -185], size: [0.19, 4], life: 0.42, color: [0.72, 0.83, 0.96], opacity: 0.28 };
const profiles = {
  waterfall: [
    { mode: WATER_FOAM, count: 22, extent: [15, 11, 0], velocity: [13, 5, 0],
      size: [12, 7], life: 0.9, color: [0.78, 0.88, 0.91], opacity: 0.36 },
    { mode: WATER_SPRAY, count: 34, extent: [11, 12, 6], velocity: [28, 7, 26],
      size: [2.4, 4.3], life: 0.74, color: [0.81, 0.90, 0.93], opacity: 0.49 },
  ],
  steam: [
    { mode: STEAM, count: 12, extent: [6, 6, 8], velocity: [1, 0, 37],
      size: [9, 15], life: 2.0, color: [0.68, 0.71, 0.74], opacity: 0.17 },
  ],
  dust_motes: [
    { mode: DUST_MOTES, count: 26, extent: [54, 54, 15], velocity: [4, 3, -1],
      size: [0.75, 0.65], life: 4.2, color: [0.85, 0.77, 0.61], opacity: 0.31 },
  ],
  dust_fog: [
    { mode: DUST_FOG, count: 8, extent: [64, 64, 16], velocity: [5, 2, 0.4],
      size: [26, 16], life: 4.8, color: [0.62, 0.53, 0.40], opacity: 0.17 },
  ],
  paper_devil: [
    { mode: PAPER, count: 10, extent: [19, 19, 10], velocity: [11, 3, 5],
      size: [1.8, 2.9], life: 2.1, color: [0.84, 0.75, 0.56], opacity: 0.55 },
  ],
  other: [],
} as const satisfies Record<Exclude<MapParticleKind, 'rain'>, readonly ParticleProfile[]>;

function particleGeometry(emitters: readonly MapParticleEmitter[]) {
  const sourceMode: number[] = [];
  const speedLife: number[] = [];
  const shapeSeed: number[] = [];
  const tint: number[] = [];
  const rainHalfSize: number[] = [];
  for (const emitter of emitters) {
    if (!emitter.start_active) continue;
    const isVolume = emitter.effect_name.replace(/_c$/, '').endsWith('/rain_volume.vpcf');
    const layers = emitter.kind === 'rain' ? [isVolume ? rainVolume : rainDrip] : profiles[emitter.kind];
    const random = generator(seedOf(`${emitter.effect_name}/${emitter.position}`));
    const [pitch, yaw, roll] = emitter.angles;
    const rotation = new Euler(roll * toRadians, pitch * toRadians, yaw * toRadians, 'ZYX');
    const world = new Vector3(...sourcePoint(emitter.position));
    for (const layer of layers) {
      const bounds = layer.mode === WATER_FOAM || layer.mode === WATER_SPRAY ? null : emitter.bounds;
      const lo = bounds?.[0] ?? layer.extent.map((value) => -value);
      const hi = bounds?.[1] ?? layer.extent;
      const color = new Color().setRGB(...emitter.tint).convertSRGBToLinear().multiply(new Color(...layer.color));
      const scale = Math.max(...emitter.scale.map(Math.abs));
      // Source Z is vertical. Convert each axis to a conservative world box for rain clipping.
      const half = new Vector3();
      if (layer.mode === RAIN_VOLUME) {
        for (const axis of [0, 1, 2] as const) {
          const basis = new Vector3().setComponent(axis, (hi[axis]! - lo[axis]!) * emitter.scale[axis] * 0.5)
            .applyEuler(rotation);
          half.x += Math.abs(basis.x);
          half.y += Math.abs(basis.z);
          half.z += Math.abs(basis.y);
        }
      }
      for (let index = 0; index < layer.count; index++) {
        const slot = [0, 1, 2].map((axis) => lerp(lo[axis]!, hi[axis]!, layer.mode === RAIN_VOLUME ? 0.5 : random())
          * emitter.scale[axis]!);
        const position = new Vector3(slot[0], slot[1], slot[2]).applyEuler(rotation);
        const sourceVelocity = layer.mode <= RAIN_DRIP ? emitter.velocity ?? layer.velocity : layer.velocity;
        const velocity = new Vector3(
          sourceVelocity[0] * (0.6 + random() * 0.8),
          sourceVelocity[1] + (random() - 0.5) * 8,
          sourceVelocity[2] * (0.7 + random() * 0.6),
        ).applyEuler(rotation);
        // Rotated rain emitters still fall under global gravity.
        if (layer.mode <= RAIN_DRIP) velocity.z = -Math.max(40, Math.abs(velocity.z));
        const [vx, vy, vz] = sourcePoint(velocity.toArray());
        const life = layer.mode === RAIN_VOLUME ? Math.max(0.1, 2 * half.y / Math.abs(vy)) : layer.life * (0.7 + random() * 0.6);
        sourceMode.push(world.x + position.x, world.y + position.z, world.z - position.y, layer.mode);
        speedLife.push(vx, vy, vz, life);
        const size = scale * (0.75 + random() * 0.5);
        shapeSeed.push(layer.size[0] * size, layer.size[1] * size, 0.8 + random() * 1.6, random());
        tint.push(color.r, color.g, color.b, layer.opacity);
        rainHalfSize.push(half.x, half.y, half.z);
      }
    }
  }
  const count = sourceMode.length / 4;
  if (count === 0) return null;
  const geometry = new BufferGeometry().setIndex([0, 1, 2, 0, 2, 3])
    .setAttribute('position', new Float32BufferAttribute([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, 1, 0], 3))
    .setAttribute('sourceMode', new InstancedBufferAttribute(new Float32Array(sourceMode), 4))
    .setAttribute('speedLife', new InstancedBufferAttribute(new Float32Array(speedLife), 4))
    .setAttribute('shapeSeed', new InstancedBufferAttribute(new Float32Array(shapeSeed), 4))
    .setAttribute('tint', new InstancedBufferAttribute(new Float32Array(tint), 4))
    .setAttribute('rainHalfSize', new InstancedBufferAttribute(new Float32Array(rainHalfSize), 3));
  return { geometry, count };
}

/** Attach root to the replay scene and sample it with the same clock as transport. */
export class MapAmbientEffectsRenderer {
  readonly root = new Group();
  private readonly uniforms = {
    seconds: { value: 0 },
    windSpeed: { value: 0 },
    windDirection: { value: new Vector3() },
  };
  private readonly ropes: Mesh<BufferGeometry, RawShaderMaterial> | null;
  private readonly particles: InstancedMesh<BufferGeometry, RawShaderMaterial> | null;

  constructor(private readonly bundle: MapAmbientBundle) {
    this.root.name = 'Map ambient effects';
    if (bundle.wind !== null) this.uniforms.windDirection.value.set(...sourcePoint(bundle.wind.direction));
    const viewportSize = new Vector2(1, 1);
    this.ropes = bundle.ropes.length === 0 ? null : new Mesh(ropeGeometry(bundle.ropes), new RawShaderMaterial({
      uniforms: { ...this.uniforms, viewportSize: { value: viewportSize } },
      glslVersion: GLSL3, vertexShader: ropeVertex, fragmentShader: ropeFragment,
      toneMapped: false, transparent: true, depthWrite: false, side: DoubleSide, forceSinglePass: true,
    }));
    if (this.ropes !== null) {
      const viewport = new Vector4();
      this.ropes.onBeforeRender = (renderer) => {
        renderer.getCurrentViewport(viewport);
        viewportSize.set(viewport.z, viewport.w);
      };
      this.root.add(this.ropes);
    }
    const particles = particleGeometry(bundle.emitters);
    this.particles = particles === null ? null : new InstancedMesh(particles.geometry, new RawShaderMaterial({
      uniforms: this.uniforms, glslVersion: GLSL3, vertexShader: particleVertex, fragmentShader: particleFragment,
      toneMapped: false, transparent: true, depthWrite: false, side: DoubleSide, forceSinglePass: true,
    }), particles.count);
    if (this.particles !== null) {
      this.particles.frustumCulled = false; // The shader places the instances.
      this.particles.renderOrder = 27;
      this.root.add(this.particles);
    }
    this.update(0);
  }

  update(seconds: number): void {
    this.root.visible = Number.isFinite(seconds);
    if (!this.root.visible) return;
    this.uniforms.seconds.value = seconds;
    this.uniforms.windSpeed.value = sampleMapWind(this.bundle.wind, seconds);
  }

  dispose(): void {
    this.root.removeFromParent();
    this.root.clear();
    for (const mesh of [this.ropes, this.particles]) {
      mesh?.geometry.dispose();
      mesh?.material.dispose();
    }
    this.particles?.dispose();
  }
}
