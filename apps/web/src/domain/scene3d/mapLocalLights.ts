import { DataTexture, FloatType, RGBAFormat } from 'three';
import type { Frustum, Vector3 } from 'three';
import { sourcePoint } from './sceneMath';
import type { Point3 } from './sceneMath';

export const MAX_BAKED_LOCAL_LIGHTS = 16;
const LIGHT_TEXELS = 12;
const FLOATS_PER_LIGHT = LIGHT_TEXELS * 4;
const KIND = { Barn: 0, Omni: 1, Rect: 2, Spot: 3 } as const;
type Plane = readonly [number, number, number, number];

/** VMSC light data in Source coordinates. Shape dimensions use Source units. */
export interface BakedLocalLight {
  readonly kind: keyof typeof KIND;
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
    indices: new Int32Array(MAX_BAKED_LOCAL_LIGHTS),
    distances: new Float64Array(MAX_BAKED_LOCAL_LIGHTS),
  };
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
): number {
  const { bounds, indices, distances } = selection;
  let count = 0;
  for (let i = 0; i < bounds.length && limit > 0; i += 1) {
    const { center, radius } = bounds[i]!;
    const x = center[0];
    const y = center[1];
    const z = center[2];
    if (frustum) {
      let outside = false;
      for (let p = 0; p < 6; p += 1) {
        const { normal, constant } = frustum.planes[p]!;
        if (normal.x * x + normal.y * y + normal.z * z + constant < -radius) {
          outside = true;
          break;
        }
      }
      if (outside) continue;
    }
    const dx = x - cameraPos.x;
    const dy = y - cameraPos.y;
    const dz = z - cameraPos.z;
    const distance = dx * dx + dy * dy + dz * dz;
    if (count === limit && distance >= distances[count - 1]!) continue;
    let slot = Math.min(count, limit - 1);
    while (slot > 0 && distance < distances[slot - 1]!) {
      indices[slot] = indices[slot - 1]!;
      distances[slot] = distances[slot - 1]!;
      slot -= 1;
    }
    indices[slot] = i;
    distances[slot] = distance;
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
      results: Array.from({ length: MAX_BAKED_LOCAL_LIGHTS + 1 }, (_, count) => new Array<BakedLocalLight>(count)),
    };
    lightSelections.set(lights, selection);
  }
  const limit = Math.max(0, Math.min(MAX_BAKED_LOCAL_LIGHTS, Math.floor(maxLights)));
  const count = rankLights(selection, cameraPos, limit, frustum);
  const active = selection.results[count]!;
  for (let i = 0; i < count; i += 1) active[i] = lights[selection.indices[i]!]!;
  return active;
}

function packLight(data: Float32Array, offset: number, light: BakedLocalLight) {
  const shape = light.shapeSize;
  const barn = light.kind === 'Barn';
  const near = barn && shape.inverseNear > 0 ? 1 / shape.inverseNear : 0;
  const shearX = shape.shear[0] / light.range;
  const shearY = shape.shear[1] / light.range;
  const nearDistance = near * Math.hypot(1, shearX, shearY);
  const colorScale = light.kind === 'Spot' || (barn && near === 0) ? 1 : (100 + nearDistance) ** 2;
  let angleBias = 1;
  let angleScale = 0;
  if (!barn && shape.outerAngle < 180) {
    const outer = Math.cos(shape.outerAngle * Math.PI / 180);
    const inner = Math.cos(Math.min(shape.innerAngle, Math.max(0, shape.outerAngle - 0.001)) * Math.PI / 180);
    angleScale = 1 / Math.max(inner - outer, light.kind === 'Spot' ? 0.01 : 1e-7);
    angleBias = -outer * angleScale;
  }
  const depthScale = light.range * shape.inverseNear;
  const nearSkirt = barn && shape.skirtNear > 0
    ? (1 + shape.skirtNear * depthScale) / ((1 + depthScale) * shape.skirtNear)
    : 0;
  const farSkirt = shape.skirt > 0 ? (1 + (barn ? (1 - shape.skirt) * depthScale : 0)) / shape.skirt : 0;
  const gates = Number(light.renderDiffuse) + 2 * Number(light.renderSpecular);
  data.set([...sourcePoint(light.position), light.range], offset);
  data.set([light.color[0] * colorScale, light.color[1] * colorScale, light.color[2] * colorScale,
    light.bakedShadowIndex ?? -1], offset + 4);
  data.set([...sourcePoint(light.direction), KIND[light.kind]], offset + 8);
  data.set([...sourcePoint(light.right), shape.width * 0.5], offset + 12);
  data.set([...sourcePoint(light.up), shape.height * 0.5], offset + 16);
  data.set([near, shearX, shearY, shape.angleSegmentHalfLength], offset + 20);
  data.set([1 - shape.softX, 1 - shape.softY, farSkirt, nearSkirt], offset + 24);
  data.set([angleBias, angleScale, shape.roundness, light.minRoughness], offset + 28);
  if (light.illumination) {
    for (let i = 0; i < 3; i += 1) {
      const [x, y, z, w] = light.illumination[i]!;
      data.set([x, z, -y, w], offset + 32 + i * 4);
    }
  }
  data.set([...light.falloff, gates], offset + 44);
}

/**
 * Create one set of bindings per map and share them across its materials.
 * Call update with the current camera position and world frustum. The texture
 * uploads only when the active membership or ordering changes.
 */
export function createBakedLocalLightUniforms(lights: readonly BakedLocalLight[]) {
  const selection = createLightSelection(lights);
  const packed = new Float32Array(lights.length * FLOATS_PER_LIGHT);
  for (let i = 0; i < lights.length; i += 1) packLight(packed, i * FLOATS_PER_LIGHT, lights[i]!);
  const data = new Float32Array(MAX_BAKED_LOCAL_LIGHTS * FLOATS_PER_LIGHT);
  const texture = new DataTexture(data, LIGHT_TEXELS, MAX_BAKED_LOCAL_LIGHTS, RGBAFormat, FloatType);
  texture.needsUpdate = true;
  const uniforms = { mapLocalLightData: { value: texture }, mapLocalLightCount: { value: 0 } };
  const uploaded = new Int32Array(MAX_BAKED_LOCAL_LIGHTS).fill(-1);

  return {
    uniforms,
    update(cameraPos: Pick<Vector3, 'x' | 'y' | 'z'>, frustum?: Frustum) {
      const count = rankLights(selection, cameraPos, MAX_BAKED_LOCAL_LIGHTS, frustum);
      let changed = false;
      for (let i = 0; i < count; i += 1) {
        const light = selection.indices[i]!;
        if (uploaded[i] === light) continue;
        uploaded[i] = light;
        const target = i * FLOATS_PER_LIGHT;
        const source = light * FLOATS_PER_LIGHT;
        for (let k = 0; k < FLOATS_PER_LIGHT; k += 1) data[target + k] = packed[source + k]!;
        changed = true;
      }
      if (changed) texture.needsUpdate = true;
      uniforms.mapLocalLightCount.value = count;
    },
    dispose() {
      texture.dispose();
    },
  };
}

// Source 2 direct-light math follows VRF lighting_barn.slang and pbr.slang
// (6cb4c32582ba9726d1c1ed9ae554b45001312064, MIT). The caller samples the
// world lightmap or LPV shadow atlas and passes its linear occlusion RGBA.
export const MAP_BAKED_LOCAL_LIGHTS_GLSL = /* glsl */`
uniform highp sampler2D mapLocalLightData;
uniform int mapLocalLightCount;

vec4 mapLocalLightTexel(int light, int field) {
  return texelFetch(mapLocalLightData, ivec2(field, light), 0);
}

float mapLocalLightSoftEdge(vec2 p, vec2 core, float roundness) {
  if (roundness == 0.0) {
    vec2 t = 1.0 - smoothstep(core, max(vec2(1.0), core + 0.00001), p);
    return t.x * t.y;
  }
  float power = 2.0 / roundness;
  vec2 outer = pow(p, vec2(power));
  float outerDist = pow(max(outer.x + outer.y, 1e-30), -1.0 / power);
  vec2 inner = pow(core.yx * p, vec2(power));
  float innerDist = core.x * core.y * pow(max(inner.x + inner.y, 1e-30), -1.0 / power);
  return innerDist < outerDist ? 1.0 - smoothstep(innerDist, outerDist, 1.0) : float(outerDist > 1.0);
}

float mapLocalBarnLight(int i, vec3 delta, vec4 axis, float range, out vec3 toLight) {
  float depth = dot(delta, axis.xyz);
  if (depth <= 0.0 || depth >= range) return 0.0;
  vec4 right = mapLocalLightTexel(i, 3);
  vec4 up = mapLocalLightTexel(i, 4);
  vec3 projection = mapLocalLightTexel(i, 5).xyz;
  float nearPlane = projection.x;
  float invProjection = nearPlane > 0.0 ? nearPlane / (nearPlane + depth) : 1.0;
  vec2 xy = abs((vec2(dot(delta, right.xyz), dot(delta, up.xyz)) - projection.yz * depth)
    * invProjection / vec2(right.w, up.w));
  if (max(xy.x, xy.y) >= 1.0) return 0.0;
  vec4 edges = mapLocalLightTexel(i, 6);
  float z = nearPlane > 0.0 ? depth * (nearPlane + range) / (range * (nearPlane + depth)) : depth / range;
  float fade = (edges.z > 0.0 ? smoothstep(0.0, 1.0, (1.0 - z) * edges.z) : 1.0)
    * (edges.w > 0.0 ? smoothstep(0.0, 1.0, z * edges.w) : 1.0);
  fade *= mapLocalLightSoftEdge(xy, edges.xy, mapLocalLightTexel(i, 7).z);
  vec3 beam = axis.xyz + right.xyz * projection.y + up.xyz * projection.z;
  if (nearPlane == 0.0) {
    toLight = normalize(-beam);
    return fade;
  }
  vec3 offset = nearPlane * beam;
  vec3 ray = -delta - offset;
  float distSq = dot(ray, ray);
  toLight = ray * inversesqrt(max(distSq, 1e-8));
  return fade / max(distSq, dot(offset, offset));
}

float mapLocalPointLight(
  int i, vec3 delta, vec4 axis, float range, vec3 falloff, out vec3 toLight
) {
  float distSq = dot(delta, delta);
  if (distSq >= range * range || distSq < 1e-8) return 0.0;
  float dist = sqrt(distSq);
  toLight = -delta / dist;
  vec2 cone = mapLocalLightTexel(i, 7).xy;
  float angle = cone.x;
  if (cone.y != 0.0) {
    float halfSegment = mapLocalLightTexel(i, 5).w;
    vec3 axisRay = delta;
    if (halfSegment > 0.0) {
      vec3 right = mapLocalLightTexel(i, 3).xyz;
      axisRay -= right * clamp(dot(delta, right), -halfSegment, halfSegment);
    }
    angle = clamp(cone.x + cone.y * dot(axis.xyz, axisRay) * inversesqrt(max(dot(axisRay, axisRay), 1e-8)), 0.0, 1.0);
  }
  if (axis.w == 3.0) {
    float clampedDist = max(dist, 1.0);
    return angle / max(dot(falloff, vec3(1.0, clampedDist, clampedDist * clampedDist)), 1.0);
  }
  float skirt = mapLocalLightTexel(i, 6).z;
  float fade = skirt > 0.0 ? smoothstep(0.0, 1.0, (1.0 - dist / range) * skirt) : 1.0;
  return angle * fade / max(distSq, 1.0);
}

// worldPosition, normal and viewDirection use Three world coordinates.
// Diffuse is incident irradiance for the caller to tint with its diffuse
// material colour. Specular already includes the material Fresnel F0.
void mapBakedLocalLights(
  vec3 worldPosition, vec3 normal, vec3 viewDirection, float roughness, vec3 f0,
  vec4 directShadowMask, out vec3 diffuse, out vec3 specular
) {
  diffuse = vec3(0.0);
  specular = vec3(0.0);
  float noV = clamp(dot(normal, viewDirection), 0.0, 1.0);
  for (int i = 0; i < ${MAX_BAKED_LOCAL_LIGHTS}; ++i) {
    if (i >= mapLocalLightCount) break;
    vec4 colour = mapLocalLightTexel(i, 1);
    int channel = int(colour.w);
    float visibility = channel < 0 ? 1.0 : 1.0 - clamp(directShadowMask[channel], 0.0, 1.0);
    if (visibility <= 0.0) continue;
    vec4 p = vec4(worldPosition, 1.0);
    if (abs(dot(mapLocalLightTexel(i, 8), p)) > 1.0 ||
        abs(dot(mapLocalLightTexel(i, 9), p)) > 1.0 ||
        abs(dot(mapLocalLightTexel(i, 10), p)) > 1.0) continue;
    vec4 origin = mapLocalLightTexel(i, 0);
    vec4 axis = mapLocalLightTexel(i, 2);
    vec3 delta = worldPosition - origin.xyz;
    vec3 lightDir;
    vec4 flags = mapLocalLightTexel(i, 11);
    float attenuation = axis.w == 0.0
      ? mapLocalBarnLight(i, delta, axis, origin.w, lightDir)
      : mapLocalPointLight(i, delta, axis, origin.w, flags.xyz, lightDir);
    if (attenuation <= 0.0) continue;
    float noL = clamp(dot(normal, lightDir), 0.0, 1.0);
    if (noL <= 0.0) continue;
    vec3 incident = colour.rgb * (attenuation * visibility * noL);
    if ((int(flags.w) & 1) != 0) diffuse += incident;
    if ((int(flags.w) & 2) == 0) continue;

    vec3 halfVector = lightDir + viewDirection;
    halfVector *= inversesqrt(max(dot(halfVector, halfVector), 1e-8));
    float noH = clamp(dot(normal, halfVector), 0.0, 1.0);
    float voH = clamp(dot(viewDirection, halfVector), 0.0, 1.0);
    float perceptual = clamp(max(roughness, mapLocalLightTexel(i, 7).w), 0.04, 1.0);
    float alpha = perceptual * perceptual;
    float k = min(alpha / (1.0 - noH * noH + alpha * alpha * noH * noH), 453.5);
    float g = (perceptual + 1.0) * (perceptual + 1.0) * 0.125;
    float smith = 0.25 / max(mix(g, 1.0, noL) * mix(g, 1.0, noV), 0.0001);
    float edge = 1.0 - voH;
    float edge2 = edge * edge;
    vec3 fresnel = f0 + (1.0 - f0) * (edge2 * edge2 * edge);
    specular += incident * fresnel * (k * k * smith);
  }
}
`;
