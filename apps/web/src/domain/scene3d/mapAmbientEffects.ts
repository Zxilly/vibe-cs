import {
  Box3, BufferGeometry, Color, DataArrayTexture, DoubleSide, Euler, Float32BufferAttribute, Group,
  InstancedBufferAttribute, InstancedMesh, LinearFilter, Mesh, RedFormat, Sphere, Vector2, Vector3, Vector4,
  type DepthTexture,
} from 'three';
import {
  Discard, Fn, If, abs, any, attribute, cameraPosition, cameraProjectionMatrix, clamp, cos, cross,
  dFdx, dFdy, dot, float, floor, fract, fwidth, greaterThan, int, inverseSqrt, length, max, min,
  mix, modelViewMatrix, modelWorldMatrix, normalize, positionLocal, pow, select, sin, sinh,
  smoothstep, sqrt, texture, uniform, varying, varyingProperty, vec2, vec3, vec4,
} from 'three/tsl';
import {
  MeshBasicNodeMaterial, type Node, type TextureNode, type UniformNode,
} from 'three/webgpu';

import type { MapScene } from '../../data/mapSceneBinary';
import {
  createDirectionalActorProbeUniforms, tslEvaluateDirectionalActorProbe,
  type MapActorProbeUniforms,
} from './mapActorProbes';
import { sourcePoint, type Point3 } from './sceneMath';
import { tslOctahedralNormal } from './tslCommon';
import { generator, seedOf, TAU } from './utilityParticles';

function mat4Col(matrix: Node<'mat4'>, index: number): Node<'vec4'> {
  return (matrix as unknown as { element(i: number): Node<'vec4'> }).element(index);
}

export const MAP_PARTICLE_KIND = {
  rain: 'rain',
  waterfall: 'waterfall',
  steam: 'steam',
  dust_motes: 'dust_motes',
  dust_fog: 'dust_fog',
  paper_devil: 'paper_devil',
  other: 'other',
} as const;
export type MapParticleKind = (typeof MAP_PARTICLE_KIND)[keyof typeof MAP_PARTICLE_KIND];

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

const AMBIENT_ATTRIBUTE = {
  position: 'position',
  span: 'span',
  curve: 'curve',
  cable: 'cable',
  cableColor: 'cableColor',
  cableNormal: 'cableNormal',
  cableParameters: 'cableParameters',
  sourceMode: 'sourceMode',
  speedLife: 'speedLife',
  gravityBounds: 'gravityBounds',
  shapeSeed: 'shapeSeed',
  appearance: 'appearance',
  tint: 'tint',
  timingMask: 'timingMask',
  controlPoint: 'controlPoint',
  visibility: 'visibility',
  emissionNoise: 'emissionNoise',
  additive: 'additive',
} as const;

const AMBIENT_USER_DATA_KEY = {
  rope: 'ambientRope',
  particles: 'ambientParticles',
} as const;

const SPAWN_SHAPE = {
  box: 'box',
  sphere: 'sphere',
  ring: 'ring',
  snapshot: 'snapshot',
} as const;

const ROPE_CONFIG = {
  wireRadiusRange: [0.35, 0.65] as const,
  wireHalfPixels: 0.65,
  wireCalibreScale: 0.85,
  cableMaterialTag: '#cables=',
  placeholderCableMaterial: 'materials/cable/csgo_placeholder_cable.vmat',
  placeholderGreyByte: 129,
  neutralNormalByte: 128,
  channelCount: 9,
  defaultReflectance: 0.04,
  minHorizontalSpan: 0.01,
  minLength: 0.001,
  maxSlack: 3,
  slackArcFactor: 0.014,
  catenaryHighBound: 8,
  catenaryIterations: 24,
  minSubdivisions: 1,
  maxSubdivisions: 64,
  maxSway: 8,
  swayLengthFactor: 0.018,
  windSwayScale: 0.025,
  maxWindGust: 2.0,
  swayBase: 0.60,
  swayOscAmp: 0.40,
  swayOscFreq: 1.52,
  coverageDiscardThreshold: 0.002,
  roughnessDerivativePower: 0.333,
  smithRoughnessScale: 0.125,
  fresnelExponent: 5.0,
} as const;

const WIND_CONFIG = {
  minPeriod: 0.01,
  baseOscFreq: 0.49,
  gustSeedStep: 2.39996,
} as const;

const PARTICLE_CONFIG = {
  vpcfMarker: '#vpcf1=',
  maskEdge: 16,
  maskHexLength: 256,
  maxMaskLayers: 255,
  maskNibbleToByte: 17,
  maxControlPoints: 64,
  renderOrder: 27,
  rootName: 'Map ambient effects',
  rainVolumeNames: ['rain_volume.vpcf', 'rain_volume.vpcf_c'] as const,
  rainVolumeInitial: 64,
  rainVolumeLife: [0.25, 0.5] as const,
  dragMultiplier: 8,
  minLife: 0.06,
  minRadius: 0.035,
  rainDensityGainCap: 3,
  sandDensityGainCap: 1.7,
  rainAlphaThreshold: 0.02,
  minActiveFraction: 0.005,
  noiseSeedStride: 4096,
  envelopeBasePadding: 20,
  envelopeRadiusScale: 1.65,
  envelopeWindScale: 0.4,
  seedJitter: 0.85,
  hashScale: 127.1,
  hashMultiplier: 43758.5453,
  birthHashSpread: 993.0,
  minOpacity: 0.0002,
  nearClipZ: -0.02,
  fadeInStreak: 0.04,
  fadeInDefault: 0.17,
  fadeOutCloud: 0.32,
  fadeOutDefault: 0.64,
  distFadeStartRatio: 0.72,
  screenRadiusSpray: 0.16,
  screenRadiusFoamSand: 0.18,
  screenRadiusDefault: 0.24,
} as const;

const MASK_HEX_PATTERN = /^[0-9a-f]{256}$/;
const toRadians = Math.PI / 180;
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;

/** Color/AO/normal values for the cable shader, in texture channel order. */
function cableMaterial(path: string | null) {
  const {
    cableMaterialTag, placeholderCableMaterial, placeholderGreyByte,
    neutralNormalByte, channelCount, defaultReflectance,
  } = ROPE_CONFIG;
  const [name, data] = (path ?? '').split(cableMaterialTag, 2);
  const wire = name === placeholderCableMaterial;
  const channels = data?.split(',').map(Number);
  // The placeholder's color VTEX is a constant grey with zero metalness.
  const grey = wire ? placeholderGreyByte / 255 : 1;
  const neutralNormal = neutralNormalByte / 255;
  const [r, g, b, metalness, nx, ny, roughness, reflectance, ao] = channels?.length === channelCount && channels.every(Number.isFinite)
    ? channels
    : [grey, grey, grey, 0, neutralNormal, neutralNormal, wire ? 1 : 0.5, defaultReflectance, 1];
  return {
    wire, metalness: metalness!, ao: ao!,
    color: new Color(r!, g!, b!).convertSRGBToLinear(),
    normal: [nx!, ny!, roughness!, reflectance!],
  };
}

/** Fit a catenary to a span in Three coordinates using its arc length. */
export function ropeCatenary(horizontal: number, rise: number, slack: number) {
  const { minHorizontalSpan, maxSlack, slackArcFactor, catenaryHighBound, catenaryIterations } = ROPE_CONFIG;
  if (horizontal < minHorizontalSpan || slack <= 0) return { q: 0, offset: 0, scale: 0 };
  const chord = Math.hypot(horizontal, rise);
  // The authored slack is a spring parameter. Map it to added arc length for
  // an analytic cable. Limit excess length on near-vertical drops.
  const arc = chord + horizontal * Math.min(slack, maxSlack) * slackArcFactor;
  const ratio = Math.sqrt((arc - rise) * (arc + rise)) / horizontal;
  let low = 0;
  let high: number = catenaryHighBound;
  for (let step = 0; step < catenaryIterations; step++) {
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
  const { minPeriod, baseOscFreq, gustSeedStep } = WIND_CONFIG;
  const [short, long] = wind.gust_interval;
  const duration = wind.gust_duration;
  const period = Math.max(minPeriod, short + long + 2 * duration);
  const phase = seconds - Math.floor(seconds / period) * period;
  const gustTime = phase < short + duration ? phase - short : phase - short - duration - long;
  const base = lerp(wind.min_speed, wind.max_speed, 0.5 + 0.5 * Math.sin(seconds * baseOscFreq));
  if (duration <= 0 || gustTime <= 0 || gustTime >= duration) return base;
  const peak = lerp(wind.gust_speed[0], wind.gust_speed[1], 0.5 + 0.5 * Math.sin(Math.floor(seconds / period) * gustSeedStep));
  return lerp(base, peak, Math.sin(Math.PI * gustTime / duration) ** 2);
}

function createRopeMaterial(
  sharedUniforms: {
    readonly seconds: UniformNode<'float', number>;
    readonly windSpeed: UniformNode<'float', number>;
    readonly windDirection: UniformNode<'vec3', Vector3>;
  },
  viewportSize: UniformNode<'vec2', Vector2>,
  sunDirection: UniformNode<'vec3', Vector3>,
  sunColor: UniformNode<'vec3', Vector3>,
  probes: MapActorProbeUniforms,
): MeshBasicNodeMaterial {
  const vLitColor = varyingProperty('vec4', 'vRopeLitColor');
  const vRibbon = varyingProperty('vec2', 'vRopeRibbon');
  const vWorldCenter = varyingProperty('vec3', 'vRopeWorldCenter');
  const vWorldTangent = varyingProperty('vec3', 'vRopeWorldTangent');
  const vMaterialNormal = varyingProperty('vec4', 'vRopeMaterialNormal');
  const vMaterialAO = varyingProperty('float', 'vRopeMaterialAO');

  const material = new MeshBasicNodeMaterial({
    toneMapped: false,
    transparent: true,
    depthWrite: false,
    side: DoubleSide,
    forceSinglePass: true,
  });

  material.vertexNode = Fn(() => {
    const span = attribute(AMBIENT_ATTRIBUTE.span, 'vec3');
    const curve = attribute(AMBIENT_ATTRIBUTE.curve, 'vec4');
    const cable = attribute(AMBIENT_ATTRIBUTE.cable, 'vec4');
    const cableColor = attribute(AMBIENT_ATTRIBUTE.cableColor, 'vec4');
    const cableNormal = attribute(AMBIENT_ATTRIBUTE.cableNormal, 'vec4');
    const cableParameters = attribute(AMBIENT_ATTRIBUTE.cableParameters, 'vec2');

    const t = curve.x;
    const q = curve.y;
    const offset = curve.z;
    const p = positionLocal.toVar();
    const tangent = span.toVar();
    const horizontal = length(span.xz);

    If(q.greaterThan(0.0), () => {
      const sag = sinh(q.mul(t)).mul(sinh(offset.add(q.mul(t.sub(1.0))))).sub(t.mul(sinh(q)).mul(sinh(offset))).mul(curve.w.mul(2.0));
      p.y.addAssign(sag);
      tangent.y.assign(horizontal.mul(sinh(offset.add(q.mul(t.mul(2.0).sub(1.0))))));
    });

    const across = select(
      horizontal.greaterThan(ROPE_CONFIG.minLength),
      vec3(span.z.negate(), 0.0, span.x).div(max(horizontal, float(ROPE_CONFIG.minLength))),
      vec3(1.0, 0.0, 0.0),
    );
    const gust = dot(across, sharedUniforms.windDirection)
      .mul(cable.z)
      .mul(clamp(sharedUniforms.windSpeed.mul(ROPE_CONFIG.windSwayScale), 0.0, ROPE_CONFIG.maxWindGust));
    const sway = gust.mul(float(ROPE_CONFIG.swayBase).add(sin(sharedUniforms.seconds.mul(ROPE_CONFIG.swayOscFreq).add(cable.w)).mul(ROPE_CONFIG.swayOscAmp)));
    p.addAssign(across.mul(sway.mul(4.0).mul(t).mul(float(1.0).sub(t))));
    tangent.addAssign(across.mul(sway.mul(4.0).mul(float(1.0).sub(t.mul(2.0)))));

    const along = normalize(tangent);
    const up = normalize(cross(along, across));
    const side = cross(up, along);

    const view = modelViewMatrix.mul(vec4(p, 1.0));
    const centre = cameraProjectionMatrix.mul(view).toVar();
    const mvAlong = modelViewMatrix.mul(vec4(along, 0.0)).xyz;
    const mvSide = modelViewMatrix.mul(vec4(side, 0.0)).xyz;
    const mvUp = modelViewMatrix.mul(vec4(up, 0.0)).xyz;
    const axis = cameraProjectionMatrix.mul(vec4(mvAlong, 0.0));
    const direction = axis.xy.mul(centre.w).sub(centre.xy.mul(axis.w)).mul(viewportSize);
    const perpendicular = vec2(direction.y.negate(), direction.x).mul(inverseSqrt(max(dot(direction, direction), float(1e-10))));
    const crossView = normalize(cross(mvAlong, normalize(view.xyz)));
    const halfWidth = length(vec2(dot(crossView, mvSide).mul(cable.x), dot(crossView, mvUp).mul(cable.y)));
    const rawRadiusPx = halfWidth.mul(mat4Col(cameraProjectionMatrix, 1).y).mul(0.5).mul(viewportSize.y).div(max(centre.w, float(0.01)));
    const radiusPx = select(cableParameters.y.greaterThan(0.5), min(rawRadiusPx, float(ROPE_CONFIG.wireHalfPixels)), rawRadiusPx);
    const outer = radiusPx.add(ROPE_CONFIG.wireHalfPixels);
    const edgeSign = select(cable.x.lessThan(0.0), float(-1.0), float(1.0));
    const ribbon = vec2(edgeSign.mul(outer), radiusPx);

    vRibbon.assign(ribbon);
    vLitColor.assign(cableColor);
    vWorldCenter.assign(modelWorldMatrix.mul(vec4(p, 1.0)).xyz);
    vWorldTangent.assign(modelWorldMatrix.mul(vec4(along, 0.0)).xyz);
    vMaterialNormal.assign(cableNormal);
    vMaterialAO.assign(cableParameters.x);

    const offsetXy = perpendicular.mul(ribbon.x.mul(2.0).mul(centre.w)).div(max(viewportSize, vec2(1.0)));
    centre.x.addAssign(offsetXy.x);
    centre.y.addAssign(offsetXy.y);
    return centre;
  })();

  material.outputNode = Fn(() => {
    // Integrate the stripe across one pixel, including subpixel wires.
    const x = vRibbon.x;
    const radius = vRibbon.y;
    const coverage = clamp(radius.sub(x).add(0.5), 0.0, 1.0).sub(clamp(radius.negate().sub(x).add(0.5), 0.0, 1.0));
    If(coverage.lessThan(ROPE_CONFIG.coverageDiscardThreshold), () => {
      Discard();
    });

    const v = normalize(cameraPosition.sub(vWorldCenter));
    const tangent = normalize(vWorldTangent);
    const side = normalize(cross(v, tangent));
    const front = cross(tangent, side);
    const u = clamp(x.div(max(radius, float(1e-6))), -1.0, 1.0);
    const geometric = side.mul(u).add(front.mul(sqrt(max(float(0.0), float(1.0).sub(u.mul(u))))));
    const normalTS = tslOctahedralNormal(vMaterialNormal.xy);
    const n = normalize(
      tangent.mul(normalTS.x)
        .sub(cross(geometric, tangent).mul(normalTS.y))
        .add(geometric.mul(normalTS.z)),
    );

    // cables 0-0: color alpha is metalness, normal blue is roughness.
    const f0 = mix(vec3(vMaterialNormal.w), vLitColor.rgb, vLitColor.a);
    const dx = dFdx(front);
    const dy = dFdy(front);
    const roughness = max(vMaterialNormal.z, pow(clamp(max(dot(dx, dx), dot(dy, dy)), 0.0, 1.0), float(ROPE_CONFIG.roughnessDerivativePower)));
    const probe = tslEvaluateDirectionalActorProbe(vWorldCenter, n, probes);
    const nl = max(dot(n, sunDirection), float(0.0));
    const direct = sunColor.mul(nl.mul(probe.a));
    const specular = vec3(0.0).toVar();

    If(nl.greaterThan(0.0), () => {
      const h = normalize(sunDirection.add(v));
      const nh = dot(n, h);
      const r2 = roughness.mul(roughness);
      const d = r2.div(max(float(1e-6), nh.mul(nh).mul(r2.mul(r2).sub(1.0)).add(1.0)));
      const k = roughness.add(1.0).mul(roughness.add(1.0)).mul(ROPE_CONFIG.smithRoughnessScale);
      const lh = max(float(0.0), dot(sunDirection, h));
      const fresnel = f0.add(vec3(1.0).sub(f0).mul(pow(max(float(1e-6), float(1.0).sub(lh)), float(ROPE_CONFIG.fresnelExponent))));
      const denom = mix(nl, float(1.0), k).mul(mix(max(dot(n, v), float(0.0)), float(1.0), k)).mul(4.0);
      specular.assign(direct.mul(fresnel).mul(d.mul(d)).div(max(denom, float(1e-6))));
    });

    const diffuse = probe.rgb.mul(vMaterialAO).add(direct).mul(vLitColor.rgb.mul(float(1.0).sub(vLitColor.a)));
    return vec4(diffuse.add(specular), coverage);
  })();

  material.userData[AMBIENT_USER_DATA_KEY.rope] = {
    seconds: sharedUniforms.seconds,
    windSpeed: sharedUniforms.windSpeed,
    windDirection: sharedUniforms.windDirection,
    viewportSize,
    sunDirection,
    sunColor,
    probes,
  };
  return material;
}

function ropeGeometry(ropes: readonly MapRopeSegment[]): BufferGeometry {
  const {
    minLength, minSubdivisions, maxSubdivisions, maxSway, swayLengthFactor,
    wireRadiusRange, wireCalibreScale,
  } = ROPE_CONFIG;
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
    if (length < minLength) continue;
    const { q, offset, scale } = ropeCatenary(Math.hypot(delta.x, delta.z), delta.y, rope.slack);
    const subdivisions = Math.max(minSubdivisions, Math.min(maxSubdivisions, rope.subdivisions));
    const phase = seedOf(`${from.join(',')}/${to.join(',')}`) * TAU;
    const sway = Math.min(maxSway, length * swayLengthFactor) * Math.min(1, rope.slack);
    const radius = rope.width * 0.5;
    const material = cableMaterial(rope.material);
    const { wire } = material;
    const calibre = (value: number) => wire
      ? Math.max(wireRadiusRange[0], Math.min(wireRadiusRange[1], value * wireCalibreScale))
      : value;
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
    .setAttribute(AMBIENT_ATTRIBUTE.position, new Float32BufferAttribute(position, 3))
    .setAttribute(AMBIENT_ATTRIBUTE.span, new Float32BufferAttribute(span, 3))
    .setAttribute(AMBIENT_ATTRIBUTE.curve, new Float32BufferAttribute(curve, 4))
    .setAttribute(AMBIENT_ATTRIBUTE.cable, new Float32BufferAttribute(cable, 4))
    .setAttribute(AMBIENT_ATTRIBUTE.cableColor, new Float32BufferAttribute(cableColor, 4))
    .setAttribute(AMBIENT_ATTRIBUTE.cableNormal, new Float32BufferAttribute(cableNormal, 4))
    .setAttribute(AMBIENT_ATTRIBUTE.cableParameters, new Float32BufferAttribute(cableParameters, 2));
  geometry.boundingSphere = bounds.getBoundingSphere(new Sphere());
  return geometry;
}

const particleModes = {
  rain: 0, ripple: 1, foam: 2, spray: 3, steam: 4, smoke: 5, dust: 6, sand: 7, leaf: 8, spark: 9, insect: 10,
} as const;
type ParticleStyle = keyof typeof particleModes;
const { rain: RAIN, ripple: RIPPLE, foam: FOAM, spray: SPRAY, steam: STEAM, smoke: SMOKE,
  dust: DUST, sand: SAND, leaf: LEAF, spark: SPARK, insect: INSECT } = particleModes;

function createParticleMaterial(
  sharedUniforms: {
    readonly seconds: UniformNode<'float', number>;
    readonly windSpeed: UniformNode<'float', number>;
    readonly windDirection: UniformNode<'vec3', Vector3>;
  },
  spriteMasks: DataArrayTexture,
): MeshBasicNodeMaterial {
  const spriteMasksNode: TextureNode = texture(spriteMasks);
  const vCorner = varyingProperty('vec2', 'vParticleCorner');
  const vRgba = varyingProperty('vec4', 'vParticleRgba');
  const vPhase = varyingProperty('float', 'vParticlePhase');
  const vVariation = varyingProperty('float', 'vParticleVariation');
  const vMaskLayer = varyingProperty('float', 'vParticleMaskLayer');
  const vBlendAlpha = varyingProperty('float', 'vParticleBlendAlpha');
  const vMode = varying(attribute(AMBIENT_ATTRIBUTE.sourceMode, 'vec4').w, 'vParticleMode').setInterpolation('flat');

  const hash = (n: Node<'float'>): Node<'float'> => fract(sin(n.mul(PARTICLE_CONFIG.hashScale)).mul(PARTICLE_CONFIG.hashMultiplier));
  const emissionSample = (time: Node<'float'>): Node<'float'> => {
    const x = floor(time);
    const t = fract(time);
    const smoothT = t.mul(t).mul(t).mul(t.mul(t.mul(6.0).sub(15.0)).add(10.0));
    return mix(hash(x), hash(x.add(1.0)), smoothT);
  };
  const triangleWave = (x: Node<'float'>): Node<'float'> => float(1.0).sub(abs(fract(x).mul(2.0).sub(1.0)));

  const material = new MeshBasicNodeMaterial({
    toneMapped: false,
    transparent: true,
    premultipliedAlpha: true,
    depthWrite: false,
    side: DoubleSide,
    forceSinglePass: true,
  });

  material.vertexNode = Fn(() => {
    const sourceMode = attribute(AMBIENT_ATTRIBUTE.sourceMode, 'vec4');
    const speedLife = attribute(AMBIENT_ATTRIBUTE.speedLife, 'vec4');
    const gravityBounds = attribute(AMBIENT_ATTRIBUTE.gravityBounds, 'vec4');
    const shapeSeed = attribute(AMBIENT_ATTRIBUTE.shapeSeed, 'vec4');
    const appearance = attribute(AMBIENT_ATTRIBUTE.appearance, 'vec4');
    const tint = attribute(AMBIENT_ATTRIBUTE.tint, 'vec4');
    const timingMask = attribute(AMBIENT_ATTRIBUTE.timingMask, 'vec4');
    const controlPoint = attribute(AMBIENT_ATTRIBUTE.controlPoint, 'vec3');
    const visibility = attribute(AMBIENT_ATTRIBUTE.visibility, 'vec4');
    const emissionNoise = attribute(AMBIENT_ATTRIBUTE.emissionNoise, 'vec4');
    const additiveAttr = attribute(AMBIENT_ATTRIBUTE.additive, 'float');

    const outPos = vec4(2.0, 2.0, 2.0, 1.0).toVar();
    vCorner.assign(positionLocal.xy);
    vRgba.assign(vec4(0.0));
    vPhase.assign(0.0);
    vVariation.assign(shapeSeed.w);
    vMaskLayer.assign(timingMask.y);
    vBlendAlpha.assign(additiveAttr);

    const view = modelViewMatrix.mul(vec4(sourceMode.xyz, 1.0)).toVar();
    const distanceLimit = appearance.w;
    const envelope = gravityBounds.w;
    const anchor = cameraProjectionMatrix.mul(view);
    const projDiag = abs(vec2(mat4Col(cameraProjectionMatrix, 0).x, mat4Col(cameraProjectionMatrix, 1).y));
    const projShift = abs(mat4Col(cameraProjectionMatrix, 2).xy);
    const clipPadding = vec2(1.0).add(projDiag).add(projShift).mul(envelope);

    const culledFrustum = view.z.lessThan(distanceLimit.negate().sub(envelope))
      .or(view.z.greaterThan(envelope))
      .or(any(greaterThan(abs(anchor.xy), clipPadding.add(anchor.w))));

    If(culledFrustum.not(), () => {
      const mode = sourceMode.w.toInt();
      const variation = shapeSeed.w;
      const activeFraction = timingMask.x;
      const life = speedLife.w;
      const clock = sharedUniforms.seconds.mul(activeFraction).div(life).add(variation);
      const phase = fract(clock).div(activeFraction);
      vPhase.assign(phase);

      const alive = phase.lessThan(1.0).toVar();
      If(alive.and(emissionNoise.y.greaterThan(0.0)), () => {
        const birth = floor(clock).sub(variation).mul(life).div(activeFraction);
        const noise = emissionSample(birth.add(emissionNoise.w).mul(emissionNoise.z));
        const rate = clamp(mix(emissionNoise.x, emissionNoise.y, noise), 0.0, 1.0);
        If(hash(floor(clock).add(variation.mul(PARTICLE_CONFIG.birthHashSpread))).greaterThanEqual(rate), () => {
          alive.assign(false);
        });
      });

      If(alive, () => {
        const age = phase.mul(life);
        const angle = variation.mul(6.2831853).toVar();
        const swing = age.mul(variation.mul(3.0).add(2.0)).add(angle);
        const inertia = float(1.0).div(float(1.0).add(appearance.z.mul(age)));
        const velocity = speedLife.xyz.add(gravityBounds.xyz.mul(age)).mul(inertia);
        const travel = speedLife.xyz.add(gravityBounds.xyz.mul(age.mul(0.5))).mul(age.mul(inertia)).toVar();
        const radius = shapeSeed.x.mul(mix(appearance.x, appearance.y, phase)).toVar();
        const distanceFade = float(1.0).toVar();

        If(visibility.y.greaterThan(visibility.x), () => {
          const cpDistance = length(modelViewMatrix.mul(vec4(controlPoint, 1.0)).xyz);
          const factor = clamp(cpDistance.sub(visibility.x).div(max(visibility.y.sub(visibility.x), float(1e-5))), 0.0, 1.0);
          distanceFade.assign(mix(visibility.z, visibility.w, factor));
          radius.mulAssign(mix(timingMask.z, timingMask.w, factor));
        });

        const size = vec2(radius).toVar();
        const brightness = float(1.0).toVar();
        const streak = mode.equal(int(RAIN)).or(mode.equal(int(SPARK)).and(shapeSeed.y.greaterThan(0.0)));
        const cloud = mode.equal(int(STEAM)).or(mode.equal(int(SMOKE))).or(mode.equal(int(SAND)));
        const wind = sharedUniforms.windDirection.mul(sharedUniforms.windSpeed);

        If(cloud.or(mode.equal(int(DUST))).or(mode.equal(int(LEAF))).or(mode.equal(int(INSECT))), () => {
          const amplitude = select(cloud, float(6.0), select(mode.equal(int(LEAF)), float(9.0), float(2.5)));
          const drift = vec2(sin(swing), cos(swing.mul(0.83))).sub(vec2(sin(angle), cos(angle.mul(0.83)))).mul(amplitude.mul(phase));
          travel.x.addAssign(drift.x);
          travel.z.addAssign(drift.y);
          travel.addAssign(wind.mul(age.mul(select(mode.equal(int(SAND)), float(0.40), float(0.10)))));
          angle.addAssign(phase.mul(0.65));
        });
        If(mode.equal(int(SAND)), () => {
          size.mulAssign(vec2(1.25, 0.50));
        });
        If(mode.equal(int(LEAF)), () => {
          const flip = cos(swing.mul(2.4));
          angle.addAssign(sin(swing).mul(1.25));
          size.mulAssign(vec2(float(0.18).add(abs(flip).mul(0.82)), 1.5));
          brightness.assign(float(0.60).add(max(float(0.0), flip).mul(0.40)));
        }).ElseIf(mode.equal(int(INSECT)), () => {
          travel.y.addAssign(sin(swing.mul(1.5)).mul(4.0));
          size.x.mulAssign(float(0.40).add(abs(sin(age.mul(52.0).add(angle))).mul(0.60)));
        }).ElseIf(mode.equal(int(SPRAY)), () => {
          size.mulAssign(vec2(0.72, 1.0));
        });

        const mvTravel = modelViewMatrix.mul(vec4(travel, 0.0)).xyz;
        view.x.addAssign(mvTravel.x);
        view.y.addAssign(mvTravel.y);
        view.z.addAssign(mvTravel.z);

        const fadeIn = smoothstep(float(0.0), select(streak, float(PARTICLE_CONFIG.fadeInStreak), float(PARTICLE_CONFIG.fadeInDefault)), phase);
        const fadeOut = float(1.0).sub(smoothstep(select(cloud, float(PARTICLE_CONFIG.fadeOutCloud), float(PARTICLE_CONFIG.fadeOutDefault)), float(1.0), phase));
        const distOut = float(1.0).sub(smoothstep(distanceLimit.mul(PARTICLE_CONFIG.distFadeStartRatio), distanceLimit, view.z.negate()));
        const opacity = tint.a.mul(distanceFade).mul(fadeIn).mul(fadeOut).mul(distOut);

        If(opacity.greaterThanEqual(PARTICLE_CONFIG.minOpacity).and(view.z.lessThanEqual(PARTICLE_CONFIG.nearClipZ)), () => {
          If(cloud.or(mode.greaterThanEqual(int(RIPPLE)).and(mode.lessThanEqual(int(SPRAY)))), () => {
            const screenRadius = select(
              mode.equal(int(SPRAY)),
              float(PARTICLE_CONFIG.screenRadiusSpray),
              select(mode.equal(int(FOAM)).or(mode.equal(int(SAND))), float(PARTICLE_CONFIG.screenRadiusFoamSand), float(PARTICLE_CONFIG.screenRadiusDefault)),
            );
            const projectedLimit = screenRadius.mul(view.z.negate()).div(max(mat4Col(cameraProjectionMatrix, 1).y, float(1e-5)));
            size.mulAssign(min(float(1.0), projectedLimit.div(max(float(0.001), max(size.x, size.y)))));
          });

          If(streak, () => {
            const alongRaw = modelViewMatrix.mul(vec4(velocity, 0.0)).xy;
            const speed = length(alongRaw);
            const along = select(speed.greaterThan(0.001), alongRaw.div(max(speed, float(0.001))), vec2(0.0, -1.0));
            const trail = min(speed.mul(shapeSeed.y), shapeSeed.z).mul(0.5);
            const offset = along.mul(positionLocal.y.mul(max(radius, trail)))
              .add(vec2(along.y, along.x.negate()).mul(positionLocal.x.mul(radius)));
            view.x.addAssign(offset.x);
            view.y.addAssign(offset.y);
          }).ElseIf(mode.equal(int(RIPPLE)).or(mode.equal(int(FOAM))), () => {
            const flatOff = modelViewMatrix.mul(vec4(positionLocal.x.mul(size.x), 0.0, positionLocal.y.mul(size.y), 0.0)).xyz;
            view.x.addAssign(flatOff.x);
            view.y.addAssign(flatOff.y);
            view.z.addAssign(flatOff.z);
          }).Else(() => {
            const c = cos(angle);
            const s = sin(angle);
            const scaled = positionLocal.xy.mul(size);
            // GLSL mat2(c, s, -s, c) * v = (c*vx - s*vy, s*vx + c*vy)
            view.x.addAssign(c.mul(scaled.x).sub(s.mul(scaled.y)));
            view.y.addAssign(s.mul(scaled.x).add(c.mul(scaled.y)));
          });

          vRgba.assign(vec4(tint.rgb.mul(brightness), opacity));
          outPos.assign(cameraProjectionMatrix.mul(view));
        });
      });
    });

    return outPos;
  })();

  material.outputNode = Fn(() => {
    const mode = vMode.toInt();
    const r2 = dot(vCorner, vCorner);
    const oval = max(float(0.0), float(1.0).sub(r2));
    const falloff = oval.mul(oval).toVar();
    const light = float(1.0).toVar();

    If(mode.equal(int(RAIN)), () => {
      const x = abs(vCorner.x);
      const taper = float(1.0).sub(abs(vCorner.y));
      falloff.assign(float(1.0).sub(smoothstep(0.29, 1.0, x)).mul(taper));
      light.addAssign(taper.mul(float(1.0).sub(smoothstep(0.0, 0.37, x))).mul(0.46));
    }).ElseIf(mode.equal(int(LEAF)), () => {
      const y = abs(vCorner.y);
      const leaf = abs(vCorner.x.sub(vCorner.y.mul(vCorner.y).mul(0.27)))
        .add(y.mul(float(0.66).add(y.mul(0.32))))
        .add(triangleWave(vCorner.y.mul(5.0)).mul(0.09));
      const edge = clamp(fwidth(leaf), 0.02, 0.24);
      falloff.assign(float(1.0).sub(smoothstep(float(0.76).sub(edge), float(0.76).add(edge), leaf)));
      light.addAssign(float(1.0).sub(smoothstep(0.0, 0.13, abs(vCorner.x))).mul(0.23));
    }).ElseIf(mode.equal(int(RIPPLE)), () => {
      const wave = abs(r2.sub(0.48).sub(vPhase.mul(0.15)));
      falloff.assign(float(1.0).sub(smoothstep(0.03, 0.23, wave)).mul(0.55));
    }).ElseIf(mode.equal(int(STEAM)).or(mode.equal(int(SMOKE))).or(mode.equal(int(SAND))).or(mode.equal(int(FOAM))), () => {
      const pUv = vCorner.add(vec2(vVariation, vPhase.mul(-0.46)));
      const low = triangleWave(pUv.x.mul(1.7).add(pUv.y.mul(1.2)).add(triangleWave(pUv.y.mul(2.2)).mul(0.42)));
      const high = triangleWave(pUv.y.mul(3.6).sub(pUv.x.mul(3.0)).add(low.mul(0.48)));
      const density = float(0.28).add(low.mul(0.49)).add(high.mul(0.23));
      falloff.mulAssign(density.mul(density));
      light.addAssign(low.mul(0.14));
    }).ElseIf(mode.equal(int(SPARK)), () => {
      const core = max(float(0.0), float(1.0).sub(r2.mul(4.0)));
      falloff.assign(falloff.mul(0.30).add(core.mul(core).mul(0.70)));
      light.assign(float(1.25).add(core.mul(1.45)));
    }).ElseIf(mode.equal(int(INSECT)), () => {
      const wing = vec2(abs(vCorner.x).sub(0.44).mul(1.75), vCorner.y.mul(1.55).add(abs(vCorner.x).mul(0.3)));
      falloff.assign(max(falloff.mul(0.62), max(float(0.0), float(1.0).sub(dot(wing, wing))).mul(0.69)));
    }).ElseIf(mode.equal(int(DUST)), () => {
      light.addAssign(triangleWave(vPhase.mul(2.0).add(vVariation)).mul(0.34));
    });

    If(vMaskLayer.greaterThan(0.0), () => {
      const maskUv = vec2(vCorner.x, vCorner.y.negate()).mul(0.5).add(0.5);
      falloff.mulAssign(spriteMasksNode.sample(maskUv).depth(vMaskLayer.toInt()).level(float(0)).r);
    });

    const alpha = vRgba.a.mul(falloff);
    return vec4(vRgba.rgb.mul(light.mul(alpha)), alpha.mul(vBlendAlpha));
  })();

  material.userData[AMBIENT_USER_DATA_KEY.particles] = {
    seconds: sharedUniforms.seconds,
    windSpeed: sharedUniforms.windSpeed,
    windDirection: sharedUniforms.windDirection,
    spriteMasks: spriteMasksNode,
  };
  return material;
}

type Range = readonly [number, number];
type VectorRange = readonly [Point3, Point3];
type ColorRange = readonly [readonly [number, number, number, number], readonly [number, number, number, number]];
type Spawn =
  | { readonly shape: typeof SPAWN_SHAPE.box; readonly bounds: VectorRange }
  | { readonly shape: typeof SPAWN_SHAPE.sphere; readonly radius: Range; readonly bias: Point3; readonly hemisphere: Point3 }
  | { readonly shape: typeof SPAWN_SHAPE.ring; readonly radius: Range }
  | { readonly shape: typeof SPAWN_SHAPE.snapshot };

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
  const spawn = emitter.bounds === null ? null : { shape: SPAWN_SHAPE.box, bounds: emitter.bounds } as const;
  const velocity = emitter.velocity === null ? null : [emitter.velocity, emitter.velocity] as const;
  const layer = { style, spawn, velocity };
  if (PARTICLE_CONFIG.rainVolumeNames.some((candidate) => candidate === name)) {
    return [{ ...layer, initial: PARTICLE_CONFIG.rainVolumeInitial, life: PARTICLE_CONFIG.rainVolumeLife }];
  }
  return emitter.kind === MAP_PARTICLE_KIND.waterfall ? [{ style: 'foam' }, layer] : [layer];
}

function finiteTuple(value: unknown, size: number): boolean {
  return Array.isArray(value) && value.length === size && value.every(Number.isFinite);
}

function tuplePair(value: unknown, size: number): boolean {
  return Array.isArray(value) && value.length === 2 && value.every((part) => finiteTuple(part, size));
}

function pointIndex(value: unknown): boolean {
  return Number.isInteger(value) && Number(value) >= 0 && Number(value) < PARTICLE_CONFIG.maxControlPoints;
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
  if (spawn == null || spawn.shape === SPAWN_SHAPE.snapshot) return true;
  if (spawn.shape === SPAWN_SHAPE.box) return tuplePair(spawn.bounds, 3);
  if (spawn.shape === SPAWN_SHAPE.ring) return finiteTuple(spawn.radius, 2);
  return spawn.shape === SPAWN_SHAPE.sphere && finiteTuple(spawn.radius, 2)
    && finiteTuple(spawn.bias, 3) && finiteTuple(spawn.hemisphere, 3);
}

function playback(emitter: MapParticleEmitter): ParticlePlayback {
  const marker = PARTICLE_CONFIG.vpcfMarker;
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
const sample = (range: Range, random: () => number) => lerp(range[0], range[1], random());
function sampleVector([lo, hi]: VectorRange, random: () => number): Vector3 {
  return new Vector3(lerp(lo[0], hi[0], random()), lerp(lo[1], hi[1], random()), lerp(lo[2], hi[2], random()));
}

function spawnPoint(spawn: Spawn | null | undefined, extent: Point3, random: () => number) {
  if (spawn?.shape === SPAWN_SHAPE.snapshot) return new Vector3();
  if (spawn?.shape === SPAWN_SHAPE.sphere || spawn?.shape === SPAWN_SHAPE.ring) {
    const angle = TAU * random();
    if (spawn.shape === SPAWN_SHAPE.ring) {
      const radius = sample(spawn.radius, random);
      return new Vector3(radius * Math.cos(angle), radius * Math.sin(angle), 0);
    }
    const z = 2 * random() - 1;
    const r = Math.sqrt(1 - z * z);
    const [minR, maxR] = spawn.radius;
    const radius = Math.cbrt(lerp(minR ** 3, maxR ** 3, random()));
    const point = [r * Math.cos(angle), r * Math.sin(angle), z] as const;
    const axis = (index: 0 | 1 | 2) => (spawn.hemisphere[index] === 0 ? point[index] : Math.abs(point[index]))
      * radius * spawn.bias[index];
    return new Vector3(axis(0), axis(1), axis(2));
  }
  const bounds = spawn?.bounds ?? [[-extent[0], -extent[1], -extent[2]], extent];
  return sampleVector(bounds, random);
}

function particleGeometry(emitters: readonly MapParticleEmitter[], wind: MapWind | null) {
  const {
    maskEdge, maxMaskLayers, maskNibbleToByte, dragMultiplier, minLife, minRadius,
    rainDensityGainCap, sandDensityGainCap, rainAlphaThreshold, minActiveFraction,
    noiseSeedStride, envelopeBasePadding, envelopeRadiusScale, envelopeWindScale, seedJitter,
  } = PARTICLE_CONFIG;
  const maskTexels = maskEdge * maskEdge;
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
  const masks = Array.from({ length: maskTexels }, () => 255);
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
      const [[from, to], [minV, maxV]] = input.remap;
      return lerp(minV, maxV, from === to ? Number(value >= to) : Math.min(1, Math.max(0, (value - from) / (to - from))));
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
      if (typeof mask === 'string' && MASK_HEX_PATTERN.test(mask)
        && (maskIds.has(mask) || maskIds.size < maxMaskLayers)) {
        maskId = maskIds.get(mask) ?? masks.length / maskTexels;
        if (!maskIds.has(mask)) {
          for (const coverage of mask) masks.push(parseInt(coverage, 16) * maskNibbleToByte);
          maskIds.set(mask, maskId);
        }
      }
      const lives = layer.life ?? profile.life;
      const points = layer.spawn?.shape === SPAWN_SHAPE.snapshot ? snapshot : undefined;
      const noise = layer.noise;
      const rate = noise === undefined ? layer.rate : Math.max(0, noise.output[1]) + (layer.rate ?? 0);
      if (noise !== undefined && rate === 0 && !layer.initial) continue;
      const expected = rate == null ? layer.initial ?? profile.count
        : Math.max(layer.initial ?? 0, rate * (lives[0] + lives[1]) * 0.5);
      const limit = Math.max(1, Math.min(profile.limit, layer.maxParticles ?? profile.limit));
      const count = Math.min(limit, Math.max(1, points?.length ?? 0, Math.round(expected)));
      const gravity = sourcePoint(layer.gravity ?? profile.gravity);
      const baseGrowth = layer.radiusScale ?? profile.growth;
      const controlRadius = layer.radiusControl === undefined ? 1 : Math.max(0, controlValue(layer.radiusControl));
      const growth = [baseGrowth[0] * controlRadius, baseGrowth[1] * controlRadius] as const;
      const trail = layer.trail ?? (layer.style === 'spark' && layer.life != null ? [0, 0] : profile.trail) ?? [0, 0];
      const velocityRange = layer.velocity ?? (layer.gravity != null ? [zero, zero] : [profile.velocity, profile.velocity]);
      const distance = Math.max(1, layer.drawDistance || profile.distance);
      const drag = Math.max(0, layer.drag ?? 0) * dragMultiplier;
      const placementTint = new Color().setRGB(...emitter.tint);
      if (layer.colorScale !== undefined) placementTint.multiply(new Color(...layer.colorScale));
      if (layer.colorControl !== undefined) {
        placementTint.multiply(new Color(...cp(layer.colorControl).value.map((value) => Math.min(1, Math.max(0, value / 255)))));
      }
      const controlAlpha = layer.alphaControl === undefined ? 1 : Math.max(0, controlValue(layer.alphaControl));
      const fade = layer.visibility;
      const densityGain = layer.style === 'rain' ? Math.min(rainDensityGainCap, Math.sqrt(Math.max(1, expected / count)))
        : layer.style === 'sand' ? Math.min(sandDensityGainCap, Math.sqrt(Math.max(1, expected / count))) : 1;
      for (let index = 0; index < count; index++) {
        const point = points?.length ? points[index % points.length] : undefined;
        const position = point === undefined ? spawnPoint(layer.spawn, profile.extent, random) : new Vector3(...point.position);
        const offset = layer.offset == null ? new Vector3() : sampleVector(layer.offset, random);
        if (layer.localOffset) position.add(offset);
        position.multiply(scale).applyEuler(rotation).add(world);
        if (!layer.localOffset) position.add(offset);
        const velocity = sampleVector(velocityRange, random).applyEuler(rotation);
        const life = Math.max(minLife, sample(lives, random));
        const radius = Math.max(minRadius, (point?.radius || sample(layer.radius ?? profile.radius, random)) * radiusScale);
        const color = new Color(...profile.color);
        if (layer.color != null) {
          const [a, b] = layer.color;
          const m = random();
          color.setRGB(lerp(a[0], b[0], m), lerp(a[1], b[1], m), lerp(a[2], b[2], m));
        }
        if (point !== undefined) color.multiply(new Color(...point.color));
        color.multiply(placementTint).convertSRGBToLinear();
        const alpha = (layer.alpha == null ? profile.opacity : sample(layer.alpha, random)) * controlAlpha;
        const maxSpeed = velocity.length() + Math.hypot(...gravity) * life;
        const padding = maxSpeed * life + envelopeRadiusScale * radius * Math.max(...growth) * Math.max(...(fade?.radius ?? [1]))
          + Math.min(maxSpeed * trail[0], trail[1]) * 0.5 + envelopeWindScale * windLimit * life + envelopeBasePadding;
        sourceMode.push(...sourcePoint(position.toArray()), mode);
        speedLife.push(...sourcePoint(velocity.toArray()), life);
        gravityBounds.push(...gravity, padding);
        shapeSeed.push(radius, trail[0], trail[1], (index + random() * seedJitter) / count);
        appearance.push(...growth, drag, distance);
        const weightedAlpha = layer.style === 'rain' && alpha >= rainAlphaThreshold ? alpha : alpha * densityGain;
        tint.push(color.r, color.g, color.b, Math.min(1, weightedAlpha));
        const fraction = (points?.length || noise !== undefined) && rate != null
          ? Math.min(1, Math.max(minActiveFraction, rate * life / count)) : 1;
        timingMask.push(fraction, maskId, ...(fade?.radius ?? [1, 1]));
        controlPoint.push(...sourcePoint(cp(layer.visibilityControlPoint).value));
        visibility.push(...(fade?.distance ?? [0, 0]), ...(fade?.alpha ?? [1, 1]));
        emissionNoise.push(...(noise === undefined || !rate ? [0, 0, 0, 0] : [
          (noise.output[0] + (layer.rate ?? 0)) / rate, (noise.output[1] + (layer.rate ?? 0)) / rate,
          noise.scale, noise.offset + seed * noiseSeedStride,
        ]));
        additive.push(layer.additive || layer.style === 'spark' ? 0 : 1);
      }
    }
  }
  const count = sourceMode.length / 4;
  if (count === 0) return null;
  const geometry = new BufferGeometry().setIndex([0, 1, 2, 0, 2, 3])
    .setAttribute(AMBIENT_ATTRIBUTE.position, new Float32BufferAttribute([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, 1, 0], 3));
  geometry.setAttribute(AMBIENT_ATTRIBUTE.controlPoint, new InstancedBufferAttribute(new Float32Array(controlPoint), 3));
  geometry.setAttribute(AMBIENT_ATTRIBUTE.additive, new InstancedBufferAttribute(new Float32Array(additive), 1));
  const vec4Attributes = [
    [AMBIENT_ATTRIBUTE.sourceMode, sourceMode],
    [AMBIENT_ATTRIBUTE.speedLife, speedLife],
    [AMBIENT_ATTRIBUTE.gravityBounds, gravityBounds],
    [AMBIENT_ATTRIBUTE.shapeSeed, shapeSeed],
    [AMBIENT_ATTRIBUTE.appearance, appearance],
    [AMBIENT_ATTRIBUTE.tint, tint],
    [AMBIENT_ATTRIBUTE.timingMask, timingMask],
    [AMBIENT_ATTRIBUTE.visibility, visibility],
    [AMBIENT_ATTRIBUTE.emissionNoise, emissionNoise],
  ] as const;
  for (const [key, data] of vec4Attributes) {
    geometry.setAttribute(key, new InstancedBufferAttribute(new Float32Array(data), 4));
  }
  const spriteMasks = new DataArrayTexture(new Uint8Array(masks), maskEdge, maskEdge, masks.length / maskTexels);
  spriteMasks.format = RedFormat;
  spriteMasks.minFilter = spriteMasks.magFilter = LinearFilter;
  spriteMasks.needsUpdate = true;
  return { geometry, count, spriteMasks };
}

function readRendererViewport(renderer: unknown, target: Vector4): boolean {
  if (typeof renderer !== 'object' || renderer === null) return false;
  if ('getViewport' in renderer && typeof renderer.getViewport === 'function') {
    renderer.getViewport(target);
    return true;
  }
  if ('getCurrentViewport' in renderer && typeof renderer.getCurrentViewport === 'function') {
    renderer.getCurrentViewport(target);
    return true;
  }
  return false;
}

function syncProbeUniforms(target: MapActorProbeUniforms, source: MapActorProbeUniforms): void {
  target.actorProbes.value = source.actorProbes.value;
  target.probeOrigin.value.copy(source.probeOrigin.value);
  target.probeInvSize.value.copy(source.probeInvSize.value);
  target.probeHalfTexel.value.copy(source.probeHalfTexel.value);
  target.hasActorProbes.value = source.hasActorProbes.value;
  target.actorProbeCube.value = source.actorProbeCube.value;
  target.actorProbeSun.value = source.actorProbeSun.value;
  target.actorProbeBoxes.value = source.actorProbeBoxes.value;
  target.actorProbeFaceSize.value.copy(source.actorProbeFaceSize.value);
  target.actorProbeBoxCount.value = source.actorProbeBoxCount.value;
}

/** Attach root to the replay scene and sample it with the same clock as transport. */
export class MapAmbientEffectsRenderer {
  readonly root = new Group();
  private readonly uniforms = {
    seconds: uniform(0),
    windSpeed: uniform(0),
    windDirection: uniform(new Vector3()),
  };
  private readonly ropes: Mesh<BufferGeometry, MeshBasicNodeMaterial> | null;
  private readonly particles: InstancedMesh<BufferGeometry, MeshBasicNodeMaterial> | null;
  private readonly spriteMasks: DataArrayTexture | null;

  constructor(private readonly bundle: MapAmbientBundle) {
    this.root.name = PARTICLE_CONFIG.rootName;
    if (bundle.wind !== null) this.uniforms.windDirection.value.set(...sourcePoint(bundle.wind.direction));
    const viewportSize = uniform(new Vector2(1, 1));
    const sunDirection = uniform(new Vector3(0, 1, 0));
    const sunColor = uniform(new Vector3());
    const ropeProbes = createDirectionalActorProbeUniforms();

    this.ropes = bundle.ropes.length === 0
      ? null
      : new Mesh(
        ropeGeometry(bundle.ropes),
        createRopeMaterial(this.uniforms, viewportSize, sunDirection, sunColor, ropeProbes),
      );
    if (this.ropes !== null) {
      const viewport = new Vector4();
      this.ropes.onBeforeRender = (renderer, scene) => {
        if (readRendererViewport(renderer, viewport)) {
          viewportSize.value.set(viewport.z, viewport.w);
        }
        const lighting = effectLighting.get(bundle) ?? effectLighting.get(scene);
        if (lighting === undefined) return;
        const sun = bundle === lighting.map.sky?.ambient ? lighting.map.sky : lighting.map.lighting;
        sunDirection.value.set(...sourcePoint(sun.sunDirection));
        sunColor.value.set(...sun.sunColor);
        syncProbeUniforms(ropeProbes, lighting.uniforms);
      };
      this.root.add(this.ropes);
    }

    const particles = particleGeometry(bundle.emitters, bundle.wind);
    this.spriteMasks = particles?.spriteMasks ?? null;
    this.particles = particles === null
      ? null
      : new InstancedMesh(
        particles.geometry,
        createParticleMaterial(this.uniforms, particles.spriteMasks),
        particles.count,
      );
    if (this.particles !== null) {
      this.particles.frustumCulled = false; // The TSL vertex node places the instances.
      this.particles.renderOrder = PARTICLE_CONFIG.renderOrder;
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
