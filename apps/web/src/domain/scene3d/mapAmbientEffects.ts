import {
  Box3, BufferGeometry, Color, DataArrayTexture, DoubleSide, Euler, Float32BufferAttribute, GLSL3, Group,
  InstancedBufferAttribute, InstancedMesh, LinearFilter, Mesh, RawShaderMaterial, RedFormat, Sphere, Vector2, Vector3, Vector4, type DepthTexture,
} from 'three';

import type { MapScene } from '../../data/mapSceneBinary';
import { DIRECTIONAL_ACTOR_PROBES, MAP_ACTOR_PROBES, mapActorProbeUniforms, type MapActorProbeUniforms } from './mapActorProbes';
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

export interface EffectLighting {
  readonly map: MapScene;
  readonly uniforms: MapActorProbeUniforms;
  readonly depth: { value: DepthTexture | null };
}

// UtilityEffects has the map and probes; cables and casings belong to
// different scene branches. Their bindings are scoped to that map/scene.
export const effectLighting = new WeakMap<object, EffectLighting>();

export const EFFECT_PROBE_GLSL = `
${MAP_ACTOR_PROBES}
${DIRECTIONAL_ACTOR_PROBES}
vec3 sourceOctahedralNormal(vec2 rg) {
  vec2 xy = vec2(rg.x + rg.y - 1.00392163, rg.x - rg.y);
  return normalize(vec3(xy, 1.0 - abs(xy.x) - abs(xy.y)));
}
`;

const toRadians = Math.PI / 180;
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const WIRE_RADIUS = [0.35, 0.65] as const;
const WIRE_HALF_PIXELS = 0.65;
const CABLE_MATERIAL_TAG = '#cables=';

/** Color/AO/normal values for the cable shader, in texture channel order. */
function cableMaterial(path: string | null) {
  const [name, data] = (path ?? '').split(CABLE_MATERIAL_TAG, 2);
  const wire = name === 'materials/cable/csgo_placeholder_cable.vmat';
  const channels = data?.split(',').map(Number);
  // The placeholder's color VTEX is a constant grey with zero metalness.
  const grey = wire ? 129 / 255 : 1;
  const [r, g, b, metalness, nx, ny, roughness, reflectance, ao] = channels?.length === 9 && channels.every(Number.isFinite)
    ? channels : [grey, grey, grey, 0, 128 / 255, 128 / 255, wire ? 1 : 0.5, 0.04, 1];
  return {
    wire, metalness: metalness!, ao: ao!,
    color: new Color(r!, g!, b!).convertSRGBToLinear(),
    normal: [nx!, ny!, roughness!, reflectance!],
  };
}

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
uniform mat4 modelMatrix;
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
in vec4 cableNormal;
in vec2 cableParameters;
out vec4 litColor;
out vec2 ribbon;
out vec3 worldCenter;
out vec3 worldTangent;
out vec4 materialNormal;
out float materialAO;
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
  if (cableParameters.y > 0.5) radiusPx = min(radiusPx, ${WIRE_HALF_PIXELS});
  float outer = radiusPx + 0.65;
  ribbon = vec2(sign(cable.x) * outer, radiusPx);
  litColor = cableColor;
  worldCenter = (modelMatrix * vec4(p, 1.0)).xyz;
  worldTangent = mat3(modelMatrix) * along;
  materialNormal = cableNormal;
  materialAO = cableParameters.x;
  centre.xy += perpendicular * (2.0 * ribbon.x * centre.w) / viewportSize;
  gl_Position = centre;
}
`;

const ropeFragment = `
precision highp float;
uniform vec3 cameraPosition;
uniform vec3 sunDirection;
uniform vec3 sunColor;
${EFFECT_PROBE_GLSL}
in vec4 litColor;
in vec2 ribbon;
in vec3 worldCenter;
in vec3 worldTangent;
in vec4 materialNormal;
in float materialAO;
out vec4 color;
void main() {
  // Integrate the stripe across one pixel, including subpixel wires.
  float x = ribbon.x;
  float radius = ribbon.y;
  float coverage = clamp(radius - x + 0.5, 0.0, 1.0) - clamp(-radius - x + 0.5, 0.0, 1.0);
  if (coverage < 0.002) discard;

  vec3 v = normalize(cameraPosition - worldCenter);
  vec3 tangent = normalize(worldTangent);
  vec3 side = normalize(cross(v, tangent));
  vec3 front = cross(tangent, side);
  float u = clamp(x / max(radius, 1e-6), -1.0, 1.0);
  vec3 geometric = side * u + front * sqrt(max(0.0, 1.0 - u * u));
  vec3 normalTS = sourceOctahedralNormal(materialNormal.xy);
  vec3 n = normalize(tangent * normalTS.x - cross(geometric, tangent) * normalTS.y + geometric * normalTS.z);

  // cables 0-0: color alpha is metalness, normal blue is roughness.
  vec3 f0 = mix(vec3(materialNormal.w), litColor.rgb, litColor.a);
  vec3 dx = dFdx(front), dy = dFdy(front);
  float roughness = max(materialNormal.z, pow(clamp(max(dot(dx, dx), dot(dy, dy)), 0.0, 1.0), 0.333));
  vec4 probe = evaluateDirectionalActorProbe(worldCenter, n);
  float nl = max(dot(n, sunDirection), 0.0);
  vec3 direct = sunColor * (nl * probe.a);
  vec3 specular = vec3(0.0);
  if (nl > 0.0) {
    vec3 h = normalize(sunDirection + v);
    float nh = dot(n, h);
    float r2 = roughness * roughness;
    float d = r2 / max(1e-6, nh * nh * (r2 * r2 - 1.0) + 1.0);
    float k = (roughness + 1.0) * (roughness + 1.0) * 0.125;
    float lh = max(0.0, dot(sunDirection, h));
    vec3 fresnel = f0 + (1.0 - f0) * pow(max(1e-6, 1.0 - lh), 5.0);
    specular = direct * fresnel * (d * d) / (4.0 * mix(nl, 1.0, k) * mix(max(dot(n, v), 0.0), 1.0, k));
  }
  vec3 diffuse = (probe.rgb * materialAO + direct) * (litColor.rgb * (1.0 - litColor.a));
  color = vec4(diffuse + specular, coverage);
}
`;

function ropeGeometry(ropes: readonly MapRopeSegment[]): BufferGeometry {
  const position: number[] = [];
  const span: number[] = [];
  const curve: number[] = [];
  const cable: number[] = [];
  const cableColor: number[] = [];
  const cableNormal: number[] = [], cableParameters: number[] = [];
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
    const phase = seedOf(`${from.join(',')}/${to.join(',')}`) * TAU;
    const sway = Math.min(8, length * 0.018) * Math.min(1, rope.slack);
    const radius = rope.width * 0.5;
    const material = cableMaterial(rope.material);
    const { wire } = material;
    const calibre = (value: number) => wire ? Math.max(WIRE_RADIUS[0], Math.min(WIRE_RADIUS[1], value * 0.85)) : value;
    const maxRadius = calibre(radius * Math.max(...rope.radius_scales[0], ...rope.radius_scales[1]));
    const base = position.length / 3;
    const tint = new Color().setRGB(...rope.color).convertSRGBToLinear().multiply(material.color);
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
        cableColor.push(color.r, color.g, color.b, material.metalness);
        cableNormal.push(...material.normal);
        cableParameters.push(material.ao, Number(wire));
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
    .setAttribute('cableColor', new Float32BufferAttribute(cableColor, 4))
    .setAttribute('cableNormal', new Float32BufferAttribute(cableNormal, 4))
    .setAttribute('cableParameters', new Float32BufferAttribute(cableParameters, 2));
  geometry.boundingSphere = bounds.getBoundingSphere(new Sphere());
  return geometry;
}

const particleModes = {
  rain: 0, ripple: 1, foam: 2, spray: 3, steam: 4, smoke: 5, dust: 6, sand: 7, leaf: 8, spark: 9, insect: 10,
} as const;
type ParticleStyle = keyof typeof particleModes;
const { rain: RAIN, ripple: RIPPLE, foam: FOAM, spray: SPRAY, steam: STEAM, smoke: SMOKE,
  dust: DUST, sand: SAND, leaf: LEAF, spark: SPARK, insect: INSECT } = particleModes;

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
in vec4 gravityBounds;
in vec4 shapeSeed;
in vec4 appearance;
in vec4 tint;
in vec4 timingMask;
in vec3 controlPoint;
in vec4 visibility;
in vec4 emissionNoise;
in float additive;
out vec2 corner;
out vec4 rgba;
flat out int mode;
flat out float phase;
flat out float variation;
flat out float maskLayer;
flat out float blendAlpha;

float hash(float n) {
  return fract(sin(n * 127.1) * 43758.5453);
}

float emissionSample(float time) {
  float x = floor(time);
  float t = fract(time);
  float smoothT = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
  return mix(hash(x), hash(x + 1.0), smoothT);
}

void main() {
  vec4 view = modelViewMatrix * vec4(sourceMode.xyz, 1.0);
  float distanceLimit = appearance.w;
  // Conservative travel envelope before particle motion and billboard math.
  float envelope = gravityBounds.w;
  vec4 anchor = projectionMatrix * view;
  vec2 clipPadding = envelope * (vec2(1.0) + abs(vec2(projectionMatrix[0].x, projectionMatrix[1].y))
    + abs(projectionMatrix[2].xy));
  if (view.z < -distanceLimit - envelope || view.z > envelope
    || any(greaterThan(abs(anchor.xy), anchor.w + clipPadding))) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }

  mode = int(sourceMode.w);
  variation = shapeSeed.w;
  maskLayer = timingMask.y;
  blendAlpha = additive;
  float activeFraction = timingMask.x;
  float life = speedLife.w;
  float clock = seconds * activeFraction / life + variation;
  phase = fract(clock) / activeFraction;
  if (phase >= 1.0) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  if (emissionNoise.y > 0.0) {
    // Evaluate the shared emission rate at birth, so a drop stays visible
    // for its entire life and sampling after a seek gives the same result.
    float birth = (floor(clock) - variation) * life / activeFraction;
    float noise = emissionSample((birth + emissionNoise.w) * emissionNoise.z);
    float rate = clamp(mix(emissionNoise.x, emissionNoise.y, noise), 0.0, 1.0);
    if (hash(floor(clock) + variation * 993.0) >= rate) {
      gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
      return;
    }
  }
  float age = phase * life;
  float angle = variation * 6.2831853;
  float swing = age * (2.0 + 3.0 * variation) + angle;
  // A bounded closed-form drag approximation to Source's per-step damping.
  float inertia = 1.0 / (1.0 + appearance.z * age);
  vec3 velocity = (speedLife.xyz + age * gravityBounds.xyz) * inertia;
  vec3 travel = age * (speedLife.xyz + 0.5 * age * gravityBounds.xyz) * inertia;
  float radius = shapeSeed.x * mix(appearance.x, appearance.y, phase);
  float distanceFade = 1.0;
  if (visibility.y > visibility.x) {
    float cpDistance = length((modelViewMatrix * vec4(controlPoint, 1.0)).xyz);
    float factor = clamp((cpDistance - visibility.x) / (visibility.y - visibility.x), 0.0, 1.0);
    distanceFade = mix(visibility.z, visibility.w, factor);
    radius *= mix(timingMask.z, timingMask.w, factor);
  }
  vec2 size = vec2(radius);
  float brightness = 1.0;
  bool streak = mode == ${RAIN} || (mode == ${SPARK} && shapeSeed.y > 0.0);
  bool cloud = mode == ${STEAM} || mode == ${SMOKE} || mode == ${SAND};
  vec3 wind = windDirection * windSpeed;
  if (cloud || mode == ${DUST} || mode == ${LEAF} || mode == ${INSECT}) {
    float amplitude = cloud ? 6.0 : mode == ${LEAF} ? 9.0 : 2.5;
    travel.xz += (vec2(sin(swing), cos(swing * 0.83)) - vec2(sin(angle), cos(angle * 0.83))) * amplitude * phase;
    travel += wind * (age * (mode == ${SAND} ? 0.40 : 0.10));
    angle += 0.65 * phase;
  }
  if (mode == ${SAND}) size *= vec2(1.25, 0.50);
  if (mode == ${LEAF}) {
    float flip = cos(swing * 2.4);
    angle += 1.25 * sin(swing);
    size *= vec2(0.18 + 0.82 * abs(flip), 1.5);
    brightness = 0.60 + 0.40 * max(0.0, flip);
  } else if (mode == ${INSECT}) {
    travel.y += 4.0 * sin(swing * 1.5);
    size.x *= 0.40 + 0.60 * abs(sin(age * 52.0 + angle));
  } else if (mode == ${SPRAY}) {
    size *= vec2(0.72, 1.0);
  }
  view.xyz += mat3(modelViewMatrix) * travel;
  float opacity = tint.a * distanceFade * smoothstep(0.0, streak ? 0.04 : 0.17, phase)
    * (1.0 - smoothstep(cloud ? 0.32 : 0.64, 1.0, phase));
  opacity *= 1.0 - smoothstep(0.72 * distanceLimit, distanceLimit, -view.z);
  if (opacity < 0.0002 || view.z > -0.02) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  if (cloud || (mode >= ${RIPPLE} && mode <= ${SPRAY})) {
    // Large translucent cards overlap at close range. Cap their projected
    // radius to bound fill cost while keeping smaller authored sizes.
    float screenRadius = mode == ${SPRAY} ? 0.16 : mode == ${FOAM} || mode == ${SAND} ? 0.18 : 0.24;
    float projectedLimit = screenRadius * -view.z / projectionMatrix[1].y;
    size *= min(1.0, projectedLimit / max(0.001, max(size.x, size.y)));
  }
  if (streak) {
    vec2 along = (mat3(modelViewMatrix) * velocity).xy;
    float speed = length(along);
    along = speed > 0.001 ? along / speed : vec2(0.0, -1.0);
    float trail = min(speed * shapeSeed.y, shapeSeed.z) * 0.5;
    view.xy += along * (position.y * max(radius, trail)) + vec2(along.y, -along.x) * (position.x * radius);
  } else if (mode == ${RIPPLE} || mode == ${FOAM}) {
    view.xyz += mat3(modelViewMatrix) * vec3(position.x * size.x, 0.0, position.y * size.y);
  } else {
    float c = cos(angle), s = sin(angle);
    view.xy += mat2(c, s, -s, c) * (position.xy * size);
  }
  corner = position.xy;
  rgba = vec4(tint.rgb * brightness, opacity);
  gl_Position = projectionMatrix * view;
}
`;

const particleFragment = `
precision mediump float;
uniform highp sampler2DArray spriteMasks;
in vec2 corner;
in vec4 rgba;
flat in int mode;
flat in float phase;
flat in float variation;
flat in float maskLayer;
flat in float blendAlpha;
out vec4 color;

float triangleWave(float x) {
  return 1.0 - abs(2.0 * fract(x) - 1.0);
}

void main() {
  float r2 = dot(corner, corner);
  float oval = max(0.0, 1.0 - r2);
  float falloff = oval * oval;
  float light = 1.0;
  if (mode == ${RAIN}) {
    float x = abs(corner.x);
    float taper = 1.0 - abs(corner.y);
    falloff = (1.0 - smoothstep(0.29, 1.0, x)) * taper;
    light += 0.46 * taper * (1.0 - smoothstep(0.0, 0.37, x));
  } else if (mode == ${LEAF}) {
    float y = abs(corner.y);
    float leaf = abs(corner.x - 0.27 * corner.y * corner.y)
      + y * (0.66 + 0.32 * y) + 0.09 * triangleWave(corner.y * 5.0);
    float edge = clamp(fwidth(leaf), 0.02, 0.24);
    falloff = 1.0 - smoothstep(0.76 - edge, 0.76 + edge, leaf);
    light += 0.23 * (1.0 - smoothstep(0.0, 0.13, abs(corner.x)));
  } else if (mode == ${RIPPLE}) {
    float wave = abs(r2 - 0.48 - 0.15 * phase);
    falloff = 0.55 * (1.0 - smoothstep(0.03, 0.23, wave));
  } else if (mode == ${STEAM} || mode == ${SMOKE} || mode == ${SAND} || mode == ${FOAM}) {
    // Advect two nested density scales across the soft optical-depth envelope.
    vec2 uv = corner + vec2(variation, -phase * 0.46);
    float low = triangleWave(1.7 * uv.x + 1.2 * uv.y + 0.42 * triangleWave(uv.y * 2.2));
    float high = triangleWave(3.6 * uv.y - 3.0 * uv.x + low * 0.48);
    float density = 0.28 + 0.49 * low + 0.23 * high;
    falloff *= density * density;
    light += 0.14 * low;
  } else if (mode == ${SPARK}) {
    float core = max(0.0, 1.0 - 4.0 * r2);
    falloff = 0.30 * falloff + 0.70 * core * core;
    light = 1.25 + 1.45 * core;
  } else if (mode == ${INSECT}) {
    vec2 wing = vec2((abs(corner.x) - 0.44) * 1.75, corner.y * 1.55 + 0.3 * abs(corner.x));
    falloff = max(falloff * 0.62, max(0.0, 1.0 - dot(wing, wing)) * 0.69);
  } else if (mode == ${DUST}) {
    light += 0.34 * triangleWave(phase * 2.0 + variation);
  }
  if (maskLayer > 0.0) {
    vec2 uv = 0.5 + 0.5 * vec2(corner.x, -corner.y);
    falloff *= textureLod(spriteMasks, vec3(uv, maskLayer), 0.0).r;
  }
  float alpha = rgba.a * falloff;
  // Premultiplied blending also supports incandescent emission in this draw.
  color = vec4(rgba.rgb * (light * alpha), alpha * blendAlpha);
}
`;

type Range = readonly [number, number];
type VectorRange = readonly [Point3, Point3];
type ColorRange = readonly [readonly [number, number, number, number], readonly [number, number, number, number]];
type Spawn =
  | { readonly shape: 'box'; readonly bounds: VectorRange }
  | { readonly shape: 'sphere'; readonly radius: Range; readonly bias: Point3; readonly hemisphere: Point3 }
  | { readonly shape: 'ring'; readonly radius: Range }
  | { readonly shape: 'snapshot' };

interface SnapshotPoint {
  readonly position: Point3;
  readonly color: Point3;
  readonly radius: number;
}

interface ControlPoint {
  readonly value: Point3;
  readonly angles?: Point3;
  readonly parent?: number;
}

interface ControlScalar {
  readonly point: number;
  readonly component: 0 | 1 | 2;
  readonly remap?: readonly [Range, Range];
}

interface ParticleLayer {
  readonly style: ParticleStyle;
  readonly texture?: string | null;
  readonly spawn?: Spawn | null;
  readonly offset?: VectorRange | null;
  readonly localOffset?: boolean;
  readonly radius?: Range | null;
  readonly radiusScale?: Range | null;
  readonly color?: ColorRange | null;
  readonly alpha?: Range | null;
  readonly life?: Range | null;
  readonly rate?: number | null;
  readonly noise?: { readonly output: Range; readonly scale: number; readonly offset: number };
  readonly initial?: number | null;
  readonly maxParticles?: number | null;
  readonly velocity?: VectorRange | null;
  readonly gravity?: Point3 | null;
  readonly drag?: number | null;
  readonly drawDistance?: number | null;
  readonly visibility?: { readonly distance: Range; readonly alpha: Range; readonly radius: Range } | null;
  readonly trail?: Range | null;
  readonly spawnControlPoint?: number;
  readonly visibilityControlPoint?: number;
  readonly radiusControl?: ControlScalar;
  readonly alphaControl?: ControlScalar;
  readonly colorControl?: number;
  readonly colorScale?: Point3;
  readonly additive?: boolean;
  readonly secondary?: boolean;
}

interface ParticlePlayback {
  readonly layers: readonly ParticleLayer[];
  readonly snapshot?: readonly SnapshotPoint[];
  readonly masks?: Readonly<Record<string, string>>;
  readonly controlPoints?: Readonly<Record<number, ControlPoint>>;
}

interface ParticleProfile {
  readonly limit: number;
  readonly count: number;
  readonly extent: Point3;
  readonly velocity: Point3;
  readonly gravity: Point3;
  readonly radius: Range;
  readonly life: Range;
  readonly color: Point3;
  readonly opacity: number;
  readonly distance: number;
  readonly growth: Range;
  readonly trail?: Range;
}

const profiles: Record<ParticleStyle, ParticleProfile> = {
  rain: { limit: 64, count: 7, extent: [10, 4, 3], velocity: [0, 0, -130], gravity: [0, 0, -220],
    radius: [0.17, 0.34], life: [0.35, 0.6], color: [0.72, 0.84, 0.96], opacity: 0.25, distance: 570,
    growth: [1, 1], trail: [0.055, 38] },
  ripple: { limit: 12, count: 5, extent: [12, 10, 0], velocity: [0, 0, 0], gravity: [0, 0, 0],
    radius: [2, 4], life: [0.4, 0.7], color: [0.76, 0.85, 0.92], opacity: 0.24, distance: 460, growth: [0.15, 2.6] },
  foam: { limit: 20, count: 14, extent: [15, 11, 0], velocity: [13, 5, 0], gravity: [0, 0, 0],
    radius: [7, 11], life: [0.6, 1.0], color: [0.82, 0.89, 0.94], opacity: 0.32, distance: 850, growth: [0.65, 1.7] },
  spray: { limit: 24, count: 20, extent: [11, 12, 6], velocity: [22, 7, 26], gravity: [0, 0, -88],
    radius: [1.4, 3.5], life: [0.45, 0.85], color: [0.81, 0.90, 0.93], opacity: 0.49, distance: 850, growth: [1, 0.7] },
  steam: { limit: 16, count: 8, extent: [5, 5, 4], velocity: [0, 0, 15], gravity: [0, 0, 7],
    radius: [7, 14], life: [1.7, 2.8], color: [0.72, 0.75, 0.77], opacity: 0.19, distance: 950, growth: [0.55, 1.8] },
  smoke: { limit: 14, count: 8, extent: [7, 7, 6], velocity: [4, 2, 19], gravity: [0, 0, 4],
    radius: [9, 17], life: [2.8, 4.2], color: [0.52, 0.49, 0.46], opacity: 0.22, distance: 1150, growth: [0.55, 2.2] },
  dust: { limit: 32, count: 14, extent: [42, 42, 15], velocity: [4, 3, -0.5], gravity: [0, 0, 0],
    radius: [0.35, 0.75], life: [2.8, 5.4], color: [0.86, 0.78, 0.61], opacity: 0.36, distance: 600, growth: [0.8, 1.0] },
  sand: { limit: 5, count: 5, extent: [64, 64, 16], velocity: [8, 2, 0.4], gravity: [0, 0, 0],
    radius: [12, 30], life: [3.8, 5.4], color: [0.66, 0.54, 0.36], opacity: 0.15, distance: 1000, growth: [0.8, 1.6] },
  leaf: { limit: 16, count: 7, extent: [19, 19, 12], velocity: [7, 3, -7], gravity: [0, 0, -3],
    radius: [1.0, 2.3], life: [2.0, 3.8], color: [0.86, 0.74, 0.49], opacity: 0.6, distance: 730, growth: [1, 1] },
  spark: { limit: 16, count: 7, extent: [3, 3, 3], velocity: [18, 12, 36], gravity: [0, 0, -80],
    radius: [0.28, 1.15], life: [0.24, 0.66], color: [1.0, 0.64, 0.28], opacity: 0.74, distance: 810,
    growth: [1, 0.65], trail: [0.022, 14] },
  insect: { limit: 8, count: 5, extent: [18, 18, 14], velocity: [2, 3, 0], gravity: [0, 0, 0],
    radius: [0.45, 0.95], life: [2.4, 4.5], color: [0.75, 0.69, 0.46], opacity: 0.68, distance: 490, growth: [1, 1] },
};

function fallbackLayers(emitter: MapParticleEmitter): ParticleLayer[] {
  const name = emitter.effect_name.slice(emitter.effect_name.lastIndexOf('/') + 1).toLowerCase();
  const styles: Record<MapParticleKind, ParticleStyle> = {
    rain: 'rain', waterfall: 'spray', steam: 'steam', dust_motes: 'dust', dust_fog: 'sand', paper_devil: 'leaf', other: 'dust',
  };
  let style = styles[emitter.kind];
  if (/rain.*ground|ripple/.test(name)) style = 'ripple';
  else if (/water_drip|(?:^|_)rain(?:_|\.)/.test(name)) style = 'rain';
  else if (/water.*spray/.test(name)) style = 'spray';
  else if (/steam|mist/.test(name)) style = 'steam';
  else if (/paper|leaf|leaves|petal|confetti|cofetti|tv_monitor_impact/.test(name)) style = 'leaf';
  else if (/ember|spark/.test(name)) style = 'spark';
  else if (/moths?|insects?|firefl|flies/.test(name)) style = 'insect';
  else if (/fog|sand|haze/.test(name)) style = 'sand';
  else if (/smoke/.test(name) || emitter.texture?.includes('/smoke')) style = 'smoke';
  const spawn = emitter.bounds === null ? null : { shape: 'box', bounds: emitter.bounds } as const;
  const velocity = emitter.velocity === null ? null : [emitter.velocity, emitter.velocity] as const;
  const layer = { style, spawn, velocity };
  if (name === 'rain_volume.vpcf' || name === 'rain_volume.vpcf_c') {
    return [{ ...layer, initial: 64, life: [0.25, 0.5] }];
  }
  return emitter.kind === 'waterfall' ? [{ style: 'foam' }, layer] : [layer];
}

function finiteTuple(value: unknown, size: number): boolean {
  return Array.isArray(value) && value.length === size && value.every(Number.isFinite);
}

function tuplePair(value: unknown, size: number): boolean {
  return Array.isArray(value) && value.length === 2 && value.every((part) => finiteTuple(part, size));
}

function pointIndex(value: unknown): boolean {
  return Number.isInteger(value) && Number(value) >= 0 && Number(value) < 64;
}

function validControlScalar(value: ControlScalar): boolean {
  return value != null && pointIndex(value.point) && Number.isInteger(value.component)
    && value.component >= 0 && value.component < 3 && (value.remap === undefined || tuplePair(value.remap, 2));
}

function validParticleLayer(layer: ParticleLayer): boolean {
  if (!layer || !Object.hasOwn(particleModes, layer.style)) return false;
  if ([layer.rate, layer.initial, layer.maxParticles, layer.drag, layer.drawDistance]
    .some((value) => value != null && !Number.isFinite(value))) return false;
  if ([layer.radius, layer.radiusScale, layer.life, layer.alpha, layer.trail]
    .some((value) => value != null && !finiteTuple(value, 2))) return false;
  if ([layer.velocity, layer.offset].some((value) => value != null && !tuplePair(value, 3))
    || (layer.color != null && !tuplePair(layer.color, 4))
    || (layer.gravity != null && !finiteTuple(layer.gravity, 3))) return false;
  if (layer.visibility != null
    && [layer.visibility.distance, layer.visibility.alpha, layer.visibility.radius]
      .some((value) => !finiteTuple(value, 2))) return false;
  if (layer.noise !== undefined && (layer.noise == null || !finiteTuple(layer.noise.output, 2)
    || !Number.isFinite(layer.noise.scale) || !Number.isFinite(layer.noise.offset))) return false;
  if ([layer.spawnControlPoint, layer.visibilityControlPoint, layer.colorControl].some((value) => value !== undefined && !pointIndex(value))
    || [layer.radiusControl, layer.alphaControl].some((value) => value !== undefined && !validControlScalar(value))
    || (layer.colorScale !== undefined && !finiteTuple(layer.colorScale, 3))) return false;
  const spawn = layer.spawn;
  if (spawn == null || spawn.shape === 'snapshot') return true;
  if (spawn.shape === 'box') return tuplePair(spawn.bounds, 3);
  if (spawn.shape === 'ring') return finiteTuple(spawn.radius, 2);
  return spawn.shape === 'sphere' && finiteTuple(spawn.radius, 2)
    && finiteTuple(spawn.bias, 3) && finiteTuple(spawn.hemisphere, 3);
}

function playback(emitter: MapParticleEmitter): ParticlePlayback {
  // The compiled map manifest carries the VPCF playback after the texture path.
  const marker = '#vpcf1=';
  const start = emitter.texture?.indexOf(marker) ?? -1;
  if (start !== -1) {
    try {
      const value = JSON.parse(emitter.texture!.slice(start + marker.length)) as ParticlePlayback | null;
      if (Array.isArray(value?.layers) && value.layers.length > 0
        && value.layers.every(validParticleLayer)
        && (value.controlPoints === undefined || value.controlPoints && Object.entries(value.controlPoints).every(
          ([index, point]) => pointIndex(Number(index)) && point && finiteTuple(point.value, 3)
            && (point.angles === undefined || finiteTuple(point.angles, 3))
            && (point.parent === undefined || pointIndex(point.parent)),
        ))
        && (value.snapshot === undefined || Array.isArray(value.snapshot) && value.snapshot.every(
          (point) => point && finiteTuple(point.position, 3) && finiteTuple(point.color, 3) && Number.isFinite(point.radius),
        ))) return value;
    } catch {
      // Keep a visible effect if the embedded resource metadata cannot be read.
    }
  }
  return { layers: fallbackLayers(emitter) };
}

const zero: Point3 = [0, 0, 0];
const maskEdge = 16;
const sample = (range: Range, random: () => number) => lerp(range[0], range[1], random());
function sampleVector([lo, hi]: VectorRange, random: () => number): Vector3 {
  return new Vector3(lerp(lo[0], hi[0], random()), lerp(lo[1], hi[1], random()), lerp(lo[2], hi[2], random()));
}

function spawnPoint(spawn: Spawn | null | undefined, extent: Point3, random: () => number) {
  if (spawn?.shape === 'snapshot') return new Vector3();
  if (spawn?.shape === 'sphere' || spawn?.shape === 'ring') {
    const angle = TAU * random();
    if (spawn.shape === 'ring') {
      const radius = sample(spawn.radius, random);
      return new Vector3(radius * Math.cos(angle), radius * Math.sin(angle), 0);
    }
    const z = 2 * random() - 1;
    const r = Math.sqrt(1 - z * z);
    const [min, max] = spawn.radius;
    const radius = Math.cbrt(lerp(min ** 3, max ** 3, random()));
    const point = [r * Math.cos(angle), r * Math.sin(angle), z] as const;
    const axis = (index: 0 | 1 | 2) => (spawn.hemisphere[index] === 0 ? point[index] : Math.abs(point[index]))
      * radius * spawn.bias[index];
    return new Vector3(axis(0), axis(1), axis(2));
  }
  const bounds = spawn?.bounds ?? [[-extent[0], -extent[1], -extent[2]], extent];
  return sampleVector(bounds, random);
}

function particleGeometry(emitters: readonly MapParticleEmitter[], wind: MapWind | null) {
  const sourceMode: number[] = [];
  const speedLife: number[] = [];
  const gravityBounds: number[] = [];
  const shapeSeed: number[] = [];
  const appearance: number[] = [];
  const tint: number[] = [];
  const timingMask: number[] = [];
  const controlPoint: number[] = [];
  const visibility: number[] = [];
  const emissionNoise: number[] = [];
  const additive: number[] = [];
  const maskIds = new Map<string, number>();
  const masks = Array.from({ length: maskEdge * maskEdge }, () => 255);
  const windLimit = wind === null ? 0 : Math.max(wind.max_speed, wind.gust_speed[1]);
  for (const emitter of emitters) {
    if (!emitter.start_active) continue;
    const { layers, snapshot, masks: authoredMasks, controlPoints: pointsByIndex } = playback(emitter);
    const seed = seedOf(`${emitter.effect_name}/${emitter.position.join(',')}`);
    const nextRandom = generator(seed);
    const scale = new Vector3(...emitter.scale);
    const radiusScale = Math.max(...emitter.scale.map(Math.abs));
    const cp0 = { value: emitter.position, angles: emitter.angles };
    const cp = (index = 0): ControlPoint => pointsByIndex?.[index] ?? cp0;
    const controlValue = (input: ControlScalar) => {
      const value = cp(input.point).value[input.component];
      if (input.remap === undefined) return value;
      const [[from, to], [min, max]] = input.remap;
      return lerp(min, max, from === to ? Number(value >= to) : Math.min(1, Math.max(0, (value - from) / (to - from))));
    };
    let samples: number[] = [];
    let profile = profiles[layers[0]!.style];
    for (const layer of layers) {
      if (!layer.secondary) {
        samples = [];
        profile = profiles[layer.style];
      }
      let sampleIndex = 0;
      const random = () => {
        if (sampleIndex === samples.length) samples.push(nextRandom());
        return samples[sampleIndex++]!;
      };
      const control = cp(layer.spawnControlPoint);
      const [pitch, yaw, roll] = control.angles ?? (control.parent === undefined ? emitter.angles : cp(control.parent).angles ?? emitter.angles);
      const rotation = new Euler(roll * toRadians, pitch * toRadians, yaw * toRadians, 'ZYX');
      const world = new Vector3(...control.value);
      const mode = particleModes[layer.style];
      const mask = layer.texture == null ? undefined : authoredMasks?.[layer.texture];
      let maskId = 0;
      if (typeof mask === 'string' && /^[0-9a-f]{256}$/.test(mask)
        && (maskIds.has(mask) || maskIds.size < 255)) {
        maskId = maskIds.get(mask) ?? masks.length / (maskEdge * maskEdge);
        if (!maskIds.has(mask)) {
          for (const coverage of mask) masks.push(parseInt(coverage, 16) * 17);
          maskIds.set(mask, maskId);
        }
      }
      const lives = layer.life ?? profile.life;
      const points = layer.spawn?.shape === 'snapshot' ? snapshot : undefined;
      const noise = layer.noise;
      const rate = noise === undefined ? layer.rate : Math.max(0, noise.output[1]) + (layer.rate ?? 0);
      if (noise !== undefined && rate === 0 && !layer.initial) continue;
      const expected = rate == null ? layer.initial ?? profile.count
        : Math.max(layer.initial ?? 0, rate * (lives[0] + lives[1]) * 0.5);
      // Thin heavy emitters within the same draw budget while keeping one slot
      // for any live layer. Snapshot rows are all represented when possible.
      const limit = Math.max(1, Math.min(profile.limit, layer.maxParticles ?? profile.limit));
      const count = Math.min(limit, Math.max(1, points?.length ?? 0, Math.round(expected)));
      const gravity = sourcePoint(layer.gravity ?? profile.gravity);
      const baseGrowth = layer.radiusScale ?? profile.growth;
      const controlRadius = layer.radiusControl === undefined ? 1 : Math.max(0, controlValue(layer.radiusControl));
      const growth = [baseGrowth[0] * controlRadius, baseGrowth[1] * controlRadius] as const;
      const trail = layer.trail ?? (layer.style === 'spark' && layer.life != null ? [0, 0] : profile.trail) ?? [0, 0];
      const velocityRange = layer.velocity ?? (layer.gravity != null ? [zero, zero] : [profile.velocity, profile.velocity]);
      const distance = Math.max(1, layer.drawDistance || profile.distance);
      const drag = Math.max(0, layer.drag ?? 0) * 8;
      const placementTint = new Color().setRGB(...emitter.tint);
      if (layer.colorScale !== undefined) placementTint.multiply(new Color(...layer.colorScale));
      if (layer.colorControl !== undefined) {
        placementTint.multiply(new Color(...cp(layer.colorControl).value.map((value) => Math.min(1, Math.max(0, value / 255)))));
      }
      const controlAlpha = layer.alphaControl === undefined ? 1 : Math.max(0, controlValue(layer.alphaControl));
      const fade = layer.visibility;
      const densityGain = layer.style === 'rain' ? Math.min(3, Math.sqrt(Math.max(1, expected / count)))
        : layer.style === 'sand' ? Math.min(1.7, Math.sqrt(Math.max(1, expected / count))) : 1;
      for (let index = 0; index < count; index++) {
        const point = points?.length ? points[index % points.length] : undefined;
        const position = point === undefined ? spawnPoint(layer.spawn, profile.extent, random) : new Vector3(...point.position);
        const offset = layer.offset == null ? new Vector3() : sampleVector(layer.offset, random);
        if (layer.localOffset) position.add(offset);
        position.multiply(scale).applyEuler(rotation).add(world);
        if (!layer.localOffset) position.add(offset);
        const velocity = sampleVector(velocityRange, random).applyEuler(rotation);
        const life = Math.max(0.06, sample(lives, random));
        const radius = Math.max(0.035, (point?.radius || sample(layer.radius ?? profile.radius, random)) * radiusScale);
        const color = new Color(...profile.color);
        if (layer.color != null) {
          const [a, b] = layer.color;
          const mix = random();
          color.setRGB(lerp(a[0], b[0], mix), lerp(a[1], b[1], mix), lerp(a[2], b[2], mix));
        }
        if (point !== undefined) color.multiply(new Color(...point.color));
        color.multiply(placementTint).convertSRGBToLinear();
        const alpha = (layer.alpha == null ? profile.opacity : sample(layer.alpha, random)) * controlAlpha;
        const maxSpeed = velocity.length() + Math.hypot(...gravity) * life;
        const padding = maxSpeed * life + 1.65 * radius * Math.max(...growth) * Math.max(...(fade?.radius ?? [1]))
          + Math.min(maxSpeed * trail[0], trail[1]) * 0.5 + 0.4 * windLimit * life + 20;
        sourceMode.push(...sourcePoint(position.toArray()), mode);
        speedLife.push(...sourcePoint(velocity.toArray()), life);
        gravityBounds.push(...gravity, padding);
        shapeSeed.push(radius, trail[0], trail[1], (index + random() * 0.85) / count);
        appearance.push(...growth, drag, distance);
        const weightedAlpha = layer.style === 'rain' && alpha >= 0.02 ? alpha : alpha * densityGain;
        tint.push(color.r, color.g, color.b, Math.min(1, weightedAlpha));
        const fraction = (points?.length || noise !== undefined) && rate != null
          ? Math.min(1, Math.max(0.005, rate * life / count)) : 1;
        timingMask.push(fraction, maskId, ...(fade?.radius ?? [1, 1]));
        controlPoint.push(...sourcePoint(cp(layer.visibilityControlPoint).value));
        visibility.push(...(fade?.distance ?? [0, 0]), ...(fade?.alpha ?? [1, 1]));
        emissionNoise.push(...(noise === undefined || !rate ? [0, 0, 0, 0] : [
          (noise.output[0] + (layer.rate ?? 0)) / rate, (noise.output[1] + (layer.rate ?? 0)) / rate,
          noise.scale, noise.offset + seed * 4096,
        ]));
        additive.push(layer.additive || layer.style === 'spark' ? 0 : 1);
      }
    }
  }
  const count = sourceMode.length / 4;
  if (count === 0) return null;
  const geometry = new BufferGeometry().setIndex([0, 1, 2, 0, 2, 3])
    .setAttribute('position', new Float32BufferAttribute([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, 1, 0], 3));
  geometry.setAttribute('controlPoint', new InstancedBufferAttribute(new Float32Array(controlPoint), 3));
  geometry.setAttribute('additive', new InstancedBufferAttribute(new Float32Array(additive), 1));
  for (const [key, data] of Object.entries({ sourceMode, speedLife, gravityBounds, shapeSeed, appearance, tint, timingMask, visibility, emissionNoise })) {
    geometry.setAttribute(key, new InstancedBufferAttribute(new Float32Array(data), 4));
  }
  const spriteMasks = new DataArrayTexture(new Uint8Array(masks), maskEdge, maskEdge, masks.length / (maskEdge * maskEdge));
  spriteMasks.format = RedFormat;
  spriteMasks.minFilter = spriteMasks.magFilter = LinearFilter;
  spriteMasks.needsUpdate = true;
  return { geometry, count, spriteMasks };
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
  private readonly spriteMasks: DataArrayTexture | null;

  constructor(private readonly bundle: MapAmbientBundle) {
    this.root.name = 'Map ambient effects';
    if (bundle.wind !== null) this.uniforms.windDirection.value.set(...sourcePoint(bundle.wind.direction));
    const viewportSize = new Vector2(1, 1);
    const sunDirection = new Vector3(0, 1, 0), sunColor = new Vector3();
    this.ropes = bundle.ropes.length === 0 ? null : new Mesh(ropeGeometry(bundle.ropes), new RawShaderMaterial({
      uniforms: { ...this.uniforms, ...mapActorProbeUniforms(), viewportSize: { value: viewportSize },
        sunDirection: { value: sunDirection }, sunColor: { value: sunColor } },
      glslVersion: GLSL3, vertexShader: ropeVertex, fragmentShader: ropeFragment,
      toneMapped: false, transparent: true, depthWrite: false, side: DoubleSide, forceSinglePass: true,
    }));
    if (this.ropes !== null) {
      const viewport = new Vector4();
      this.ropes.onBeforeRender = (renderer, scene, _camera, _geometry, material) => {
        renderer.getCurrentViewport(viewport);
        viewportSize.set(viewport.z, viewport.w);
        const lighting = effectLighting.get(bundle) ?? effectLighting.get(scene);
        if (lighting === undefined) return;
        const sun = bundle === lighting.map.sky?.ambient ? lighting.map.sky : lighting.map.lighting;
        sunDirection.set(...sourcePoint(sun.sunDirection));
        sunColor.set(...sun.sunColor);
        // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- onBeforeRender receives this rope mesh's own RawShaderMaterial
        Object.assign((material as RawShaderMaterial).uniforms, lighting.uniforms);
      };
      this.root.add(this.ropes);
    }
    const particles = particleGeometry(bundle.emitters, bundle.wind);
    this.spriteMasks = particles?.spriteMasks ?? null;
    this.particles = particles === null ? null : new InstancedMesh(particles.geometry, new RawShaderMaterial({
      uniforms: { ...this.uniforms, spriteMasks: { value: particles.spriteMasks } },
      glslVersion: GLSL3, vertexShader: particleVertex, fragmentShader: particleFragment,
      toneMapped: false, transparent: true, premultipliedAlpha: true, depthWrite: false, side: DoubleSide, forceSinglePass: true,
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
    this.spriteMasks?.dispose();
  }
}
