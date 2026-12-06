import { DataTexture, FloatType, RGBAFormat } from 'three';
import type { Frustum, Vector3 } from 'three';
import {
  Break, Continue, If, Loop, abs, all, any, bitAnd, cameraPosition, clamp, dot, equal, float,
  fract, greaterThanEqual, int, inverseSqrt, ivec2, max, min, mix, normalize, pow, select,
  shiftRight, smoothstep, sqrt, texture, textureLoad, uniform, uniformArray, vec2, vec3, vec4,
} from 'three/tsl';
import type { Node, TextureNode, UniformArrayNode, UniformNode } from 'three/webgpu';

import { sourcePoint } from './sceneMath';
import type { Point3 } from './sceneMath';

export const MAX_BAKED_LOCAL_LIGHTS = 16;

export const LOCAL_LIGHT_KIND = {
  Barn: 0,
  Omni: 1,
  Rect: 2,
  Spot: 3,
} as const;
export type BakedLocalLightKind = keyof typeof LOCAL_LIGHT_KIND;

export const LOCAL_LIGHT_TEXEL = {
  positionRange: 0,
  colorShadow: 1,
  directionKind: 2,
  rightHalfWidth: 3,
  upHalfHeight: 4,
  projectionSegment: 5,
  softnessSkirts: 6,
  coneRoughness: 7,
  illuminationPlane0: 8,
  illuminationPlane1: 9,
  illuminationPlane2: 10,
  falloffGates: 11,
} as const;

const LOCAL_LIGHT_CONFIG = {
  texelsPerLight: 12,
  floatsPerTexel: 4,
  floatsPerLight: 12 * 4,
  priorityDistance: 512,
  budgetFeather: 0.15,
  frustumMargin: 64,
  cookieEdge: 32,
  cookieRows: Math.ceil(32 ** 2 / 12),
  cookieMarker: '#rgb32=',
  cookieHexCharsPerTexel: 6,
  cookieHexCharsPerChannel: 2,
  intensityDistanceBias: 100,
  outerAngleMaxDeg: 180,
  innerAngleMarginDeg: 0.001,
  spotMinCosDelta: 0.01,
  defaultMinCosDelta: 1e-7,
  noBakedShadowSlot: -1,
  illuminationPlaneCount: 3,
  gateDiffuseBit: 1,
  gateSpecularBit: 2,
  gateCookieShift: 2,
  srgbThreshold: 0.04045,
  srgbSlope: 12.92,
  srgbOffset: 0.055,
  srgbScale: 1.055,
  srgbExponent: 2.4,
  minPerceptualRoughness: 0.04,
  ggxDistributionCap: 453.5,
  smithRoughnessScale: 0.125,
  smithVisibilityFactor: 0.25,
  smithMinDenom: 0.0001,
} as const;

const COOKIE_HEX_PATTERN = /^[\da-f]+$/i;
type Plane = readonly [number, number, number, number];

/** VMSC light data in Source coordinates. Shape dimensions use Source units. */
export interface BakedLocalLight {
  readonly kind: BakedLocalLightKind;
  readonly position: Point3;
  readonly direction: Point3;
  readonly right: Point3;
  readonly up: Point3;
  readonly color: Point3;
  readonly lumens: number | null;
  readonly range: number;
  readonly falloff: Point3;
  readonly shapeSize: {
    readonly width: number;
    readonly height: number;
    readonly inverseNear: number;
    readonly shear: readonly [number, number];
    readonly softX: number;
    readonly softY: number;
    readonly skirt: number;
    readonly skirtNear: number;
    readonly roundness: number;
    readonly innerAngle: number;
    readonly outerAngle: number;
    readonly angleSegmentHalfLength: number;
  };
  readonly bakedShadowIndex: 1 | 2 | 3 | null;
  readonly minRoughness: number;
  readonly distanceFade?: readonly [number, number] | null;
  readonly priority?: number | null;
  readonly renderDiffuse: boolean;
  readonly renderSpecular: boolean;
  readonly illumination: readonly [Plane, Plane, Plane] | null;
  readonly cookie: string | null;
}

interface LightBounds {
  readonly center: Point3;
  readonly radius: number;
}

function lightBounds(light: BakedLocalLight): LightBounds {
  if (light.illumination) {
    const center: [number, number, number] = [0, 0, 0];
    let radiusSquared = 0;
    for (const [x, y, z, w] of light.illumination) {
      const extentSquared = 1 / (x * x + y * y + z * z);
      center[0] -= x * w * extentSquared;
      center[1] -= y * w * extentSquared;
      center[2] -= z * w * extentSquared;
      radiusSquared += extentSquared;
    }
    return { center: sourcePoint(center), radius: Math.sqrt(radiusSquared) };
  }
  const shape = light.shapeSize;
  const scale = 1 + light.range * shape.inverseNear;
  const radius = light.kind === 'Barn'
    ? Math.hypot(light.range, shape.width * 0.5 * scale + Math.abs(shape.shear[0]),
      shape.height * 0.5 * scale + Math.abs(shape.shear[1]))
    : light.range;
  return { center: sourcePoint(light.position), radius };
}

function createLightSelection(lights: readonly BakedLocalLight[]) {
  return {
    bounds: lights.map(lightBounds),
    lights,
    positions: lights.map(({ position }) => sourcePoint(position)),
    indices: new Int32Array(MAX_BAKED_LOCAL_LIGHTS + 1),
    priorities: new Float64Array(MAX_BAKED_LOCAL_LIGHTS + 1),
    coverage: new Float64Array(lights.length),
  };
}

function smoothUnit(value: number): number {
  const t = Math.max(0, Math.min(value, 1));
  return t * t * (3 - 2 * t);
}

type LightSelection = ReturnType<typeof createLightSelection>;
const lightSelections = new WeakMap<
  readonly BakedLocalLight[],
  LightSelection & { readonly results: BakedLocalLight[][] }
>();

function rankLights(
  selection: LightSelection,
  cameraPos: Pick<Vector3, 'x' | 'y' | 'z'>,
  limit: number,
  frustum: Frustum | undefined,
  margin: number,
): number {
  const { bounds, indices, priorities, coverage, lights, positions } = selection;
  const authoredPriority = (index: number) => lights[index]!.priority ?? 0;
  let count = 0;
  if (!(limit > 0)) return 0;
  for (let i = 0; i < bounds.length; i += 1) {
    const { center, radius } = bounds[i]!;
    const x = center[0];
    const y = center[1];
    const z = center[2];
    let clearance = Infinity;
    if (frustum !== undefined) {
      for (const { normal, constant } of frustum.planes) {
        clearance = Math.min(clearance, normal.x * x + normal.y * y + normal.z * z + constant + radius);
      }
    }
    const light = lights[i]!;
    let visible = clearance >= 0 ? 1 : margin > 0 ? smoothUnit(1 + clearance / margin) : 0;
    if (visible > 0 && light.distanceFade) {
      const [start, end] = light.distanceFade;
      const [px, py, pz] = positions[i]!;
      const dx = Math.max(0, Math.abs(cameraPos.x - px) - light.range);
      const dy = Math.max(0, Math.abs(cameraPos.y - py) - light.range);
      const dz = Math.max(0, Math.abs(cameraPos.z - pz) - light.range);
      const distanceSquared = dx * dx + dy * dy + dz * dz;
      const startSquared = start * start;
      const endSquared = end * end;
      if (distanceSquared >= endSquared) continue;
      if (distanceSquared > startSquared) visible *= (endSquared - distanceSquared) / (endSquared - startSquared);
    }
    if (visible === 0) continue;
    coverage[i] = visible;
    const distance = Math.hypot(x - cameraPos.x, y - cameraPos.y, z - cameraPos.z);
    const priority = visible / (1 + distance / LOCAL_LIGHT_CONFIG.priorityDistance);
    const outranks = (slot: number) => {
      const difference = authoredPriority(i) - authoredPriority(indices[slot]!);
      return difference > 0 || (difference === 0 && priority > priorities[slot]!);
    };
    if (count === limit && !outranks(count - 1)) continue;
    let slot = Math.min(count, limit - 1);
    while (slot > 0 && outranks(slot - 1)) {
      indices[slot] = indices[slot - 1]!;
      priorities[slot] = priorities[slot - 1]!;
      slot -= 1;
    }
    indices[slot] = i;
    priorities[slot] = priority;
    count = Math.min(count + 1, limit);
  }
  return count;
}

/**
 * Select lights by influence-centre distance in Three world coordinates.
 * Supply the camera's world frustum to cull spheres outside the view. The
 * result is scratch storage for this immutable light list, reused by count.
 */
export function selectActiveLocalLights(
  lights: readonly BakedLocalLight[],
  cameraPos: Pick<Vector3, 'x' | 'y' | 'z'>,
  maxLights = MAX_BAKED_LOCAL_LIGHTS,
  frustum?: Frustum,
): readonly BakedLocalLight[] {
  let selection = lightSelections.get(lights);
  if (!selection) {
    selection = {
      ...createLightSelection(lights),
      results: Array.from({ length: MAX_BAKED_LOCAL_LIGHTS + 1 }, (_, count) => Array.from<BakedLocalLight>({ length: count })),
    };
    lightSelections.set(lights, selection);
  }
  const limit = Math.max(0, Math.min(MAX_BAKED_LOCAL_LIGHTS, Math.floor(maxLights)));
  const count = rankLights(selection, cameraPos, limit, frustum, 0);
  const active = selection.results[count]!;
  for (let i = 0; i < count; i += 1) active[i] = lights[selection.indices[i]!]!;
  return active;
}

function packLight(data: Float32Array, offset: number, light: BakedLocalLight, cookieLayer: number) {
  const shape = light.shapeSize;
  const barn = light.kind === 'Barn';
  const near = barn && shape.inverseNear > 0 ? 1 / shape.inverseNear : 0;
  const shearX = shape.shear[0] / light.range;
  const shearY = shape.shear[1] / light.range;
  const nearDistance = near * Math.hypot(1, shearX, shearY);
  const colorScale = light.kind === 'Spot' || (barn && near === 0)
    ? 1
    : (LOCAL_LIGHT_CONFIG.intensityDistanceBias + nearDistance) ** 2;
  let angleBias = 1;
  let angleScale = 0;
  if (!barn && shape.outerAngle < LOCAL_LIGHT_CONFIG.outerAngleMaxDeg) {
    const outer = Math.cos(shape.outerAngle * Math.PI / LOCAL_LIGHT_CONFIG.outerAngleMaxDeg);
    const inner = Math.cos(
      Math.min(shape.innerAngle, Math.max(0, shape.outerAngle - LOCAL_LIGHT_CONFIG.innerAngleMarginDeg))
        * Math.PI / LOCAL_LIGHT_CONFIG.outerAngleMaxDeg,
    );
    angleScale = 1 / Math.max(
      inner - outer,
      light.kind === 'Spot' ? LOCAL_LIGHT_CONFIG.spotMinCosDelta : LOCAL_LIGHT_CONFIG.defaultMinCosDelta,
    );
    angleBias = -outer * angleScale;
  }
  const depthScale = light.range * shape.inverseNear;
  const nearSkirt = barn && shape.skirtNear > 0
    ? (1 + shape.skirtNear * depthScale) / ((1 + depthScale) * shape.skirtNear)
    : 0;
  const farSkirt = shape.skirt > 0 ? (1 + (barn ? (1 - shape.skirt) * depthScale : 0)) / shape.skirt : 0;
  const gates = (light.renderDiffuse ? LOCAL_LIGHT_CONFIG.gateDiffuseBit : 0)
    + (light.renderSpecular ? LOCAL_LIGHT_CONFIG.gateSpecularBit : 0)
    + (cookieLayer << LOCAL_LIGHT_CONFIG.gateCookieShift);
  const stride = LOCAL_LIGHT_CONFIG.floatsPerTexel;
  data.set([...sourcePoint(light.position), light.range], offset + LOCAL_LIGHT_TEXEL.positionRange * stride);
  data.set([
    light.color[0] * colorScale,
    light.color[1] * colorScale,
    light.color[2] * colorScale,
    light.bakedShadowIndex ?? LOCAL_LIGHT_CONFIG.noBakedShadowSlot,
  ], offset + LOCAL_LIGHT_TEXEL.colorShadow * stride);
  data.set([...sourcePoint(light.direction), LOCAL_LIGHT_KIND[light.kind]], offset + LOCAL_LIGHT_TEXEL.directionKind * stride);
  data.set([...sourcePoint(light.right), shape.width * 0.5], offset + LOCAL_LIGHT_TEXEL.rightHalfWidth * stride);
  data.set([...sourcePoint(light.up), shape.height * 0.5], offset + LOCAL_LIGHT_TEXEL.upHalfHeight * stride);
  data.set([near, shearX, shearY, shape.angleSegmentHalfLength], offset + LOCAL_LIGHT_TEXEL.projectionSegment * stride);
  data.set([1 - shape.softX, 1 - shape.softY, farSkirt, nearSkirt], offset + LOCAL_LIGHT_TEXEL.softnessSkirts * stride);
  data.set([angleBias, angleScale, shape.roundness, light.minRoughness], offset + LOCAL_LIGHT_TEXEL.coneRoughness * stride);
  if (light.illumination) {
    for (let i = 0; i < LOCAL_LIGHT_CONFIG.illuminationPlaneCount; i += 1) {
      const [x, y, z, w] = light.illumination[i]!;
      data.set([x, z, -y, w], offset + (LOCAL_LIGHT_TEXEL.illuminationPlane0 + i) * stride);
    }
  }
  data.set([...light.falloff, gates], offset + LOCAL_LIGHT_TEXEL.falloffGates * stride);
}

function packCookies(lights: readonly BakedLocalLight[]) {
  const {
    cookieEdge, cookieRows, cookieMarker, cookieHexCharsPerTexel, cookieHexCharsPerChannel,
    floatsPerLight, floatsPerTexel, srgbThreshold, srgbSlope, srgbOffset, srgbScale, srgbExponent,
  } = LOCAL_LIGHT_CONFIG;
  const cookieTexelCount = cookieEdge ** 2;
  const cookieHexLength = cookieTexelCount * cookieHexCharsPerTexel;
  const layers = new Map<string, number>();
  const cookieLayers = lights.map(({ cookie, kind }) => {
    if (cookie === null || (kind !== 'Barn' && kind !== 'Rect')) return 0;
    const cached = layers.get(cookie);
    if (cached !== undefined) return cached;
    const at = cookie.lastIndexOf(cookieMarker);
    const rgb = at === -1 ? '' : cookie.slice(at + cookieMarker.length);
    if (rgb.length !== cookieHexLength || !COOKIE_HEX_PATTERN.test(rgb)) return 0;
    const layer = layers.size + 1;
    layers.set(cookie, layer);
    return layer;
  });
  const data = new Float32Array((MAX_BAKED_LOCAL_LIGHTS + layers.size * cookieRows) * floatsPerLight);
  for (const [cookie, layer] of layers) {
    const rgb = cookie.slice(-cookieHexLength);
    const offset = (MAX_BAKED_LOCAL_LIGHTS + (layer - 1) * cookieRows) * floatsPerLight;
    for (let texel = 0; texel < cookieTexelCount; texel += 1) {
      for (let channel = 0; channel < 3; channel += 1) {
        const at = cookieHexCharsPerTexel * texel + cookieHexCharsPerChannel * channel;
        const srgb = Number.parseInt(rgb.slice(at, at + cookieHexCharsPerChannel), 16) / 255;
        data[offset + floatsPerTexel * texel + channel] = srgb <= srgbThreshold
          ? srgb / srgbSlope
          : ((srgb + srgbOffset) / srgbScale) ** srgbExponent;
      }
    }
  }
  return { data, cookieLayers };
}

export interface BakedLocalLightUniforms {
  readonly mapLocalLightData: TextureNode;
  readonly mapLocalLightCount: UniformNode<'int', number>;
  readonly mapLocalLightWeight: UniformArrayNode<'float'>;
  readonly weights: Float32Array;
}

export interface BakedLocalLightBinding {
  readonly uniforms: BakedLocalLightUniforms;
  /** Currently active lights in exact `mapLocalLightData` row order `[0 .. count - 1]`. */
  readonly activeLights: readonly BakedLocalLight[];
  update(cameraPos: Pick<Vector3, 'x' | 'y' | 'z'>, frustum?: Frustum): readonly BakedLocalLight[];
  dispose(): void;
}

/**
 * Create one set of TSL bindings per map and share them across its materials.
 * Call `update` with the current camera position and world frustum. The texture
 * uploads only when the active membership or ordering changes, and `activeLights`
 * stays aligned with `mapLocalLightData` rows.
 */
export function createBakedLocalLightUniforms(lights: readonly BakedLocalLight[]): BakedLocalLightBinding {
  const { texelsPerLight, floatsPerLight, frustumMargin, budgetFeather } = LOCAL_LIGHT_CONFIG;
  const selection = createLightSelection(lights);
  const { data, cookieLayers } = packCookies(lights);
  const packed = new Float32Array(lights.length * floatsPerLight);
  for (let i = 0; i < lights.length; i += 1) packLight(packed, i * floatsPerLight, lights[i]!, cookieLayers[i]!);
  // Cookie tiles follow the active rows in the same texture, so lightmapped
  // and layered materials do not need another fragment sampler.
  const dataTexture = new DataTexture(data, texelsPerLight, data.length / floatsPerLight, RGBAFormat, FloatType);
  dataTexture.needsUpdate = true;
  const weights = new Float32Array(MAX_BAKED_LOCAL_LIGHTS);
  const weightValues = Array.from(weights);
  const uniforms: BakedLocalLightUniforms = {
    mapLocalLightData: texture(dataTexture),
    mapLocalLightCount: uniform(0, 'int'),
    mapLocalLightWeight: uniformArray(weightValues, 'float'),
    weights,
  };
  const uploaded = new Int32Array(MAX_BAKED_LOCAL_LIGHTS).fill(-1);
  const active: BakedLocalLight[] = [];

  return {
    uniforms,
    get activeLights(): readonly BakedLocalLight[] {
      return active;
    },
    update(cameraPos: Pick<Vector3, 'x' | 'y' | 'z'>, frustum?: Frustum): readonly BakedLocalLight[] {
      const ranked = rankLights(selection, cameraPos, MAX_BAKED_LOCAL_LIGHTS + 1, frustum, frustumMargin);
      const count = Math.min(ranked, MAX_BAKED_LOCAL_LIGHTS);
      // At a tie for the last slot both candidates reach zero before swapping.
      const excluded = ranked > count ? lights[selection.indices[count]!] : undefined;
      let changed = false;
      active.length = count;
      for (let i = 0; i < count; i += 1) {
        const lightIndex = selection.indices[i]!;
        const light = lights[lightIndex]!;
        active[i] = light;
        const cutoff = excluded && (excluded.priority ?? 0) === (light.priority ?? 0)
          ? selection.priorities[count]! : 0;
        const weight = selection.coverage[lightIndex]! * (cutoff === 0 ? 1
          : smoothUnit((selection.priorities[i]! / cutoff - 1) / budgetFeather));
        weights[i] = weight;
        weightValues[i] = weight;
        if (uploaded[i] === lightIndex) continue;
        uploaded[i] = lightIndex;
        const target = i * floatsPerLight;
        const source = lightIndex * floatsPerLight;
        for (let k = 0; k < floatsPerLight; k += 1) data[target + k] = packed[source + k]!;
        changed = true;
      }
      if (changed) dataTexture.needsUpdate = true;
      uniforms.mapLocalLightCount.value = count;
      return active;
    },
    dispose() {
      dataTexture.dispose();
    },
  };
}

/** Optional dynamic shadow visibility hook for local lights (row index `0 .. count - 1`). */
export type LocalShadowVisibilityFn = (
  lightIndexNode: Node<'int'>,
  worldPosNode: Node<'vec3'>,
  normalNode: Node<'vec3'>,
  lightDirNode: Node<'vec3'>,
) => Node<'float'>;

export interface BakedLocalLightsOptions {
  readonly viewDirectionNode?: Node<'vec3'>;
  readonly directShadowMaskNode?: Node<'vec4'>;
  readonly ambientNormalNode?: Node<'vec3'>;
  readonly puddleScatteringNode?: Node<'float'>;
  readonly puddleDiffuseFn?: (
    ambientNormal: Node<'vec3'>,
    wetNormal: Node<'vec3'>,
    lightDir: Node<'vec3'>,
    scattering: Node<'float'>,
  ) => Node<'float'>;
  readonly transmissiveNormalNode?: Node<'vec3'>;
}

export interface BakedLocalLightsResult {
  readonly diffuse: Node<'vec3'>;
  readonly specular: Node<'vec3'>;
  readonly transmitted: Node<'vec3'>;
}

function tslSoftEdge(p: Node<'vec2'>, core: Node<'vec2'>, roundness: Node<'float'>): Node<'float'> {
  const result = float(0.0).toVar();
  If(roundness.equal(0.0), () => {
    const t = vec2(1.0).sub(smoothstep(core, max(vec2(1.0), core.add(0.00001)), p));
    result.assign(t.x.mul(t.y));
  }).Else(() => {
    const power = float(2.0).div(max(roundness, float(1e-5)));
    const safeP = max(p, vec2(1e-6));
    const outer = pow(safeP, vec2(power));
    const outerDist = pow(max(outer.x.add(outer.y), float(1e-30)), float(-1.0).div(power));
    const inner = pow(max(vec2(core.y, core.x).mul(safeP), vec2(1e-6)), vec2(power));
    const innerDist = core.x.mul(core.y).mul(pow(max(inner.x.add(inner.y), float(1e-30)), float(-1.0).div(power)));
    const smooth = float(1.0).sub(smoothstep(innerDist, outerDist, float(1.0)));
    const hard = select(outerDist.greaterThan(1.0), float(1.0), float(0.0));
    result.assign(select(innerDist.lessThan(outerDist), smooth, hard));
  });
  return result;
}

function tslProjectCookie(
  dataTex: TextureNode,
  layer: Node<'int'>,
  ndc: Node<'vec2'>,
): Node<'vec3'> {
  const { cookieEdge, cookieRows, texelsPerLight } = LOCAL_LIGHT_CONFIG;
  const cookieMaxCoord = cookieEdge - 1;
  const cookieTexel = (pixel: Node<'ivec2'>): Node<'vec3'> => {
    const texel = pixel.x.add(pixel.y.mul(int(cookieEdge)));
    const col = texel.mod(int(texelsPerLight));
    const row = int(MAX_BAKED_LOCAL_LIGHTS)
      .add(layer.sub(int(1)).mul(int(cookieRows)))
      .add(texel.div(int(texelsPerLight)));
    return textureLoad(dataTex, ivec2(col, row), int(0)).rgb;
  };

  // The authored Source basis stores left and up; convert left to clip X.
  const projected = vec2(ndc.x.negate(), ndc.y);
  const uv = projected.mul(vec2(0.5, -0.5)).add(0.5);
  const p = clamp(uv.mul(float(cookieEdge)).sub(0.5), 0.0, float(cookieMaxCoord));
  const a = ivec2(p.x.toInt(), p.y.toInt());
  const b = (min as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>)(
    a.add(ivec2(1, 1)),
    ivec2(cookieMaxCoord, cookieMaxCoord),
  );
  const f = fract(p);
  const row0 = mix(cookieTexel(a), cookieTexel(ivec2(b.x, a.y)), f.x);
  const row1 = mix(cookieTexel(ivec2(a.x, b.y)), cookieTexel(b), f.x);
  return mix(row0, row1, f.y);
}

/**
 * Evaluates CS2 baked local lights (Barn, Omni, Rect, Spot) with projected
 * cookies, lightmap/LPV shadow masks, optional wetness diffuse lobe, optional
 * foliage back-transmission, and optional dynamic local shadow visibility.
 *
 * Returns separate incident `diffuse`, Fresnel-weighted `specular`, and
 * `transmitted` radiance nodes.
 */
export function tslBakedLocalLightsDetailed(
  worldPosNode: Node<'vec3'>,
  normalNode: Node<'vec3'>,
  roughnessNode: Node<'float'>,
  f0Node: Node<'vec3'>,
  localLightUniforms: BakedLocalLightUniforms,
  localShadowVisibility?: LocalShadowVisibilityFn,
  options: BakedLocalLightsOptions = {},
): BakedLocalLightsResult {
  const { mapLocalLightData, mapLocalLightCount, mapLocalLightWeight } = localLightUniforms;
  const viewDirection = options.viewDirectionNode ?? normalize(cameraPosition.sub(worldPosNode));
  const directShadowMask = options.directShadowMaskNode ?? vec4(0.0);
  const { ambientNormalNode, puddleScatteringNode, puddleDiffuseFn, transmissiveNormalNode } = options;

  const lightTexel = (lightIndex: Node<'int'>, field: number): Node<'vec4'> =>
    textureLoad(mapLocalLightData, ivec2(int(field), lightIndex), int(0));

  const diffuse = vec3(0.0).toVar();
  const specular = vec3(0.0).toVar();
  const transmitted = vec3(0.0).toVar();
  const noV = clamp(dot(normalNode, viewDirection), 0.0, 1.0);

  Loop({ start: int(0), end: int(MAX_BAKED_LOCAL_LIGHTS), type: 'int', condition: '<' }, ({ i }) => {
    If(i.greaterThanEqual(mapLocalLightCount), () => {
      Break();
    });
    const weight = mapLocalLightWeight.element(i);
    If(weight.lessThanEqual(0.0), () => {
      Continue();
    });

    const colour = lightTexel(i, LOCAL_LIGHT_TEXEL.colorShadow);
    const channel = colour.w.toInt();
    const occluded = select(
      channel.lessThan(int(2)),
      select(channel.equal(int(0)), directShadowMask.x, directShadowMask.y),
      select(channel.equal(int(2)), directShadowMask.z, directShadowMask.w),
    );
    const visibility = select(
      channel.lessThan(int(0)),
      float(1.0),
      float(1.0).sub(clamp(occluded, 0.0, 1.0)),
    ).toVar();
    If(visibility.lessThanEqual(0.0), () => {
      Continue();
    });

    const p = vec4(worldPosNode, 1.0);
    If(
      abs(dot(lightTexel(i, LOCAL_LIGHT_TEXEL.illuminationPlane0), p)).greaterThan(1.0)
        .or(abs(dot(lightTexel(i, LOCAL_LIGHT_TEXEL.illuminationPlane1), p)).greaterThan(1.0))
        .or(abs(dot(lightTexel(i, LOCAL_LIGHT_TEXEL.illuminationPlane2), p)).greaterThan(1.0)),
      () => {
        Continue();
      },
    );

    const origin = lightTexel(i, LOCAL_LIGHT_TEXEL.positionRange);
    const axis = lightTexel(i, LOCAL_LIGHT_TEXEL.directionKind);
    const delta = worldPosNode.sub(origin.xyz);
    const flags = lightTexel(i, LOCAL_LIGHT_TEXEL.falloffGates);
    const gates = flags.w.toInt();
    const cookieLayer = shiftRight(gates, int(LOCAL_LIGHT_CONFIG.gateCookieShift));
    const lightDir = vec3(0.0).toVar();
    const cookie = vec3(1.0).toVar();
    const attenuation = float(0.0).toVar();

    If(axis.w.equal(LOCAL_LIGHT_KIND.Barn), () => {
      // Barn light
      const depth = dot(delta, axis.xyz);
      const range = origin.w;
      If(depth.greaterThan(0.0).and(depth.lessThan(range)), () => {
        const right = lightTexel(i, LOCAL_LIGHT_TEXEL.rightHalfWidth);
        const up = lightTexel(i, LOCAL_LIGHT_TEXEL.upHalfHeight);
        const projection = lightTexel(i, LOCAL_LIGHT_TEXEL.projectionSegment).xyz;
        const nearPlane = projection.x;
        const invProjection = select(nearPlane.greaterThan(0.0), nearPlane.div(nearPlane.add(depth)), float(1.0));
        const ndc = vec2(dot(delta, right.xyz), dot(delta, up.xyz))
          .sub(projection.yz.mul(depth))
          .mul(invProjection)
          .div(vec2(right.w, up.w));
        const xy = abs(ndc);
        If(max(xy.x, xy.y).lessThan(1.0), () => {
          const edges = lightTexel(i, LOCAL_LIGHT_TEXEL.softnessSkirts);
          const z = select(
            nearPlane.greaterThan(0.0),
            depth.mul(nearPlane.add(range)).div(range.mul(nearPlane.add(depth))),
            depth.div(range),
          );
          const farFade = select(edges.z.greaterThan(0.0), smoothstep(0.0, 1.0, float(1.0).sub(z).mul(edges.z)), float(1.0));
          const nearFade = select(edges.w.greaterThan(0.0), smoothstep(0.0, 1.0, z.mul(edges.w)), float(1.0));
          const fade = farFade.mul(nearFade);
          If(cookieLayer.greaterThan(int(0)), () => {
            cookie.assign(tslProjectCookie(mapLocalLightData, cookieLayer, ndc));
          }).Else(() => {
            cookie.assign(vec3(tslSoftEdge(xy, edges.xy, lightTexel(i, LOCAL_LIGHT_TEXEL.coneRoughness).z)));
          });
          const beam = axis.xyz.add(right.xyz.mul(projection.y)).add(up.xyz.mul(projection.z));
          If(nearPlane.equal(0.0), () => {
            lightDir.assign(normalize(beam.negate()));
            attenuation.assign(fade);
          }).Else(() => {
            const offset = beam.mul(nearPlane);
            const ray = delta.negate().sub(offset);
            const distSq = dot(ray, ray);
            lightDir.assign(ray.mul(inverseSqrt(max(distSq, float(1e-8)))));
            attenuation.assign(fade.div(max(distSq, dot(offset, offset))));
          });
        });
      });
    }).Else(() => {
      // Omni / Rect / Spot light
      const distSq = dot(delta, delta);
      const range = origin.w;
      If(distSq.lessThan(range.mul(range)).and(distSq.greaterThanEqual(1e-8)), () => {
        const dist = sqrt(distSq);
        lightDir.assign(delta.negate().div(dist));
        const cone = lightTexel(i, LOCAL_LIGHT_TEXEL.coneRoughness).xy;
        const angle = cone.x.toVar();
        If(cone.y.notEqual(0.0), () => {
          const halfSegment = lightTexel(i, LOCAL_LIGHT_TEXEL.projectionSegment).w;
          const axisRay = delta.toVar();
          If(halfSegment.greaterThan(0.0), () => {
            const rightDir = lightTexel(i, LOCAL_LIGHT_TEXEL.rightHalfWidth).xyz;
            axisRay.subAssign(rightDir.mul(clamp(dot(delta, rightDir), halfSegment.negate(), halfSegment)));
          });
          angle.assign(clamp(
            cone.x.add(cone.y.mul(dot(axis.xyz, axisRay)).mul(inverseSqrt(max(dot(axisRay, axisRay), float(1e-8))))),
            0.0,
            1.0,
          ));
        });
        If(axis.w.equal(LOCAL_LIGHT_KIND.Spot), () => {
          const clampedDist = max(dist, float(1.0));
          attenuation.assign(angle.div(max(dot(flags.xyz, vec3(1.0, clampedDist, clampedDist.mul(clampedDist))), float(1.0))));
        }).Else(() => {
          const skirt = lightTexel(i, LOCAL_LIGHT_TEXEL.softnessSkirts).z;
          const fade = select(skirt.greaterThan(0.0), smoothstep(0.0, 1.0, float(1.0).sub(dist.div(range)).mul(skirt)), float(1.0));
          attenuation.assign(angle.mul(fade).div(max(distSq, float(1.0))));
        });
      });
    });

    If(attenuation.lessThanEqual(0.0), () => {
      Continue();
    });

    If(axis.w.equal(LOCAL_LIGHT_KIND.Rect).and(cookieLayer.greaterThan(int(0))), () => {
      const right = lightTexel(i, LOCAL_LIGHT_TEXEL.rightHalfWidth);
      const up = lightTexel(i, LOCAL_LIGHT_TEXEL.upHalfHeight);
      If(right.w.greaterThan(0.0).and(up.w.greaterThan(0.0)), () => {
        const ndc = vec2(dot(delta, right.xyz), dot(delta, up.xyz)).div(vec2(right.w, up.w));
        If(dot(delta, axis.xyz).lessThanEqual(0.0).or(any(greaterThanEqual(abs(ndc), vec2(1.0)))), () => {
          Continue();
        });
        cookie.assign(tslProjectCookie(mapLocalLightData, cookieLayer, ndc));
      });
    });

    If(all(equal(cookie, vec3(0.0))), () => {
      Continue();
    });

    if (localShadowVisibility !== undefined) {
      visibility.mulAssign(localShadowVisibility(i, worldPosNode, normalNode, lightDir));
      If(visibility.lessThanEqual(0.0), () => {
        Continue();
      });
    }

    const noL = clamp(dot(normalNode, lightDir), 0.0, 1.0);

    if (transmissiveNormalNode !== undefined) {
      // AddTransmissiveLight runs for every light and is not under the diffuse gate.
      const backNoL = clamp(dot(transmissiveNormalNode, lightDir).negate(), 0.0, 1.0);
      transmitted.addAssign(colour.rgb.mul(cookie).mul(attenuation.mul(visibility).mul(weight).mul(backNoL)));
    }

    const diffuseGate = bitAnd(gates, int(LOCAL_LIGHT_CONFIG.gateDiffuseBit)).notEqual(int(0));
    const specularGate = bitAnd(gates, int(LOCAL_LIGHT_CONFIG.gateSpecularBit)).notEqual(int(0));

    if (ambientNormalNode !== undefined && puddleScatteringNode !== undefined && puddleDiffuseFn !== undefined) {
      If(diffuseGate, () => {
        const diffuseNoL = puddleDiffuseFn(ambientNormalNode, normalNode, lightDir, puddleScatteringNode);
        diffuse.addAssign(colour.rgb.mul(cookie).mul(attenuation.mul(visibility).mul(diffuseNoL).mul(weight)));
      });
      If(noL.lessThanEqual(0.0).or(specularGate.not()), () => {
        Continue();
      });
    } else {
      If(noL.lessThanEqual(0.0), () => {
        Continue();
      });
      const incidentDiff = colour.rgb.mul(cookie).mul(attenuation.mul(visibility).mul(noL).mul(weight));
      If(diffuseGate, () => {
        diffuse.addAssign(incidentDiff);
      });
      If(specularGate.not(), () => {
        Continue();
      });
    }

    const incident = colour.rgb.mul(cookie).mul(attenuation.mul(visibility).mul(noL).mul(weight));
    const halfVectorRaw = lightDir.add(viewDirection);
    const halfVector = halfVectorRaw.mul(inverseSqrt(max(dot(halfVectorRaw, halfVectorRaw), float(1e-8))));
    const noH = clamp(dot(normalNode, halfVector), 0.0, 1.0);
    const voH = clamp(dot(viewDirection, halfVector), 0.0, 1.0);
    const perceptual = clamp(
      max(roughnessNode, lightTexel(i, LOCAL_LIGHT_TEXEL.coneRoughness).w),
      LOCAL_LIGHT_CONFIG.minPerceptualRoughness,
      1.0,
    );
    const alpha = perceptual.mul(perceptual);
    const denom = float(1.0).sub(noH.mul(noH)).add(alpha.mul(alpha).mul(noH).mul(noH));
    const k = min(alpha.div(max(denom, float(1e-6))), float(LOCAL_LIGHT_CONFIG.ggxDistributionCap));
    const g = perceptual.add(1.0).mul(perceptual.add(1.0)).mul(LOCAL_LIGHT_CONFIG.smithRoughnessScale);
    const smith = float(LOCAL_LIGHT_CONFIG.smithVisibilityFactor).div(
      max(mix(g, float(1.0), noL).mul(mix(g, float(1.0), noV)), float(LOCAL_LIGHT_CONFIG.smithMinDenom)),
    );
    const edge = float(1.0).sub(voH);
    const edge2 = edge.mul(edge);
    const fresnel = f0Node.add(vec3(1.0).sub(f0Node).mul(edge2.mul(edge2).mul(edge)));
    specular.addAssign(incident.mul(fresnel).mul(k.mul(k).mul(smith)));
  });

  return { diffuse, specular, transmitted };
}

/**
 * Evaluates CS2 baked local lights and returns total lit radiance
 * (`diffuseNode * localDiffuse + localSpecular`), ready to add to direct lighting.
 */
export function tslBakedLocalLights(
  worldPosNode: Node<'vec3'>,
  normalNode: Node<'vec3'>,
  roughnessNode: Node<'float'>,
  f0Node: Node<'vec3'>,
  diffuseNode: Node<'vec3'>,
  localLightUniforms: BakedLocalLightUniforms,
  localShadowVisibility?: LocalShadowVisibilityFn,
  options?: BakedLocalLightsOptions,
): Node<'vec3'> {
  const { diffuse, specular } = tslBakedLocalLightsDetailed(
    worldPosNode,
    normalNode,
    roughnessNode,
    f0Node,
    localLightUniforms,
    localShadowVisibility,
    options,
  );
  return diffuseNode.mul(diffuse).add(specular);
}
