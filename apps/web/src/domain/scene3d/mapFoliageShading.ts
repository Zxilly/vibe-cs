import type { Texture } from 'three';

import type { MapBatch, MapMaterial } from '../../data/mapSceneBinary';
import type { MapActorProbeUniforms } from './mapActorProbes';
import type { Uniforms } from './mapSceneMaterials';

type Foliage = NonNullable<NonNullable<NonNullable<MapMaterial['response']>['effects']>['foliage']>;
type FoliageSurface = NonNullable<Foliage['surface']> & { readonly vertexLighting?: readonly number[] };

export function bindFoliageShading(
  material: MapMaterial, batch: MapBatch, texture: (index: number, srgb: boolean) => Texture,
  defines: Record<string, string | number>, uniforms: Uniforms,
): void {
  const foliage = material.response?.effects?.foliage;
  if (foliage == null) return;
  defines['MAP_FOLIAGE_SURFACE'] = '';
  uniforms['foliageNormalRoughness'] = { value: foliage.surface?.normalRoughness ?? [1, 1, 1] };
  const surface: FoliageSurface | undefined = foliage.surface ?? undefined;
  const authored = surface?.vertexLighting;
  if (authored !== undefined && (authored[0] !== 0 || authored[2] !== 0)) {
    defines['MAP_FOLIAGE_VERTEX_LIGHTING'] = '';
    uniforms['foliageVertexLighting'] = { value: authored };
  }
  if (material.twoSided && foliage.surface?.flipBackfaceNormals === false) {
    defines['MAP_FOLIAGE_KEEP_BACKFACE_NORMAL'] = '';
  }
  if (!foliage.backfaceNdotl || batch.light === null && batch.lightmapUvs === null) return;
  if (foliage.useAlbedoForTransmissive) {
    defines['MAP_FOLIAGE_TRANSMISSIVE_ALBEDO'] = '';
  } else if (foliage.transmissiveTexture !== null) {
    uniforms['foliageTransmissiveMap'] = { value: texture(foliage.transmissiveTexture, true) };
  } else return;
  defines['MAP_FOLIAGE_TRANSMISSIVE'] = '';
  if (foliage.surface?.disableTransmissiveShadows) defines['MAP_FOLIAGE_BAKED_TRANSMISSIVE_SHADOWS'] = '';
}

/** Lightmapped foliage reads isotropic irradiance. Probe-lit foliage can sample both sides. */
export function bindFoliageProbes(probes: MapActorProbeUniforms): Uniforms {
  const { actorProbeCube, actorProbeSun, actorProbeBoxes, actorProbeFaceSize, actorProbeBoxCount } = probes;
  return { actorProbeCube, actorProbeSun, actorProbeBoxes, actorProbeFaceSize, actorProbeBoxCount };
}

// The foliage VCS flips N and B on backfaces and also inverts the decoded Y on
// frontfaces. The derivative UV frame gives the resulting invariant tangent
// axes and already orients its geometric normal towards the viewer.
export const FOLIAGE_NORMAL_GLSL = `
#ifdef MAP_FOLIAGE_SURFACE
uniform vec3 foliageNormalRoughness;
vec3 mapFoliageNormal(vec3 facedNormal) {
  #ifdef MAP_FOLIAGE_KEEP_BACKFACE_NORMAL
    return facedNormal * (gl_FrontFacing ? 1.0 : -1.0);
  #else
    return facedNormal;
  #endif
}
vec2 mapFoliageRoughness(vec2 roughness, vec3 geometricNormal) {
  vec3 x = dFdx(geometricNormal), y = dFdy(geometricNormal);
  float geometricRoughness = pow(clamp(max(dot(x, x), dot(y, y)), 0.0, 1.0), 0.333);
  vec2 authored = ((roughness - vec2(0.5)) * foliageNormalRoughness.y + vec2(0.5)) * foliageNormalRoughness.z;
  return max(vec2(geometricRoughness), clamp(authored, 0.0, 1.0));
}
// The selected permutation seeds both lanes from normal.b. The direct lobe
// reads x and the environment fit reads their mean (28-40, lines 251–260, 531, 678, 981).
float mapFoliageRoughness(float roughness, vec3 geometricNormal) {
  return mapFoliageRoughness(vec2(roughness), geometricNormal).x;
}

#ifdef MAP_FOLIAGE_VERTEX_LIGHTING
uniform vec4 foliageVertexLighting;
varying vec2 vFoliageHeightAlpha;
#endif
vec2 mapFoliageVertexResponse() {
  #ifdef MAP_FOLIAGE_VERTEX_LIGHTING
    vec2 paint = clamp(vFoliageHeightAlpha, vec2(0.001), vec2(1.0));
    float ao = mix(1.0, pow(paint.y, foliageVertexLighting.y), foliageVertexLighting.x);
    float height = 1.0 + foliageVertexLighting.z * pow(paint.x, foliageVertexLighting.w);
    return vec2(ao, height);
  #else
    return vec2(1.0);
  #endif
}
#endif
`;

export const FOLIAGE_TRANSMISSION_GLSL = `
#ifdef MAP_FOLIAGE_PROBES
vec4 mapFoliageProbeLight(vec4 baked, vec3 normal) {
  vec4 light = baked;
  if (actorProbeBoxCount > 0) light = sampleDirectionalActorProbe(mapWorldPosition(), normal);
  return light;
}
#endif
#ifdef MAP_FOLIAGE_TRANSMISSIVE
  #ifndef MAP_FOLIAGE_TRANSMISSIVE_ALBEDO
    uniform sampler2D foliageTransmissiveMap;
  #endif
vec3 mapFoliageTransmission(vec3 albedo, vec3 normal, float bakedSun) {
  #ifdef MAP_FOLIAGE_TRANSMISSIVE_ALBEDO
    vec3 transmissiveColor = albedo;
  #else
    vec3 transmissiveColor = texture2D(foliageTransmissiveMap, vMapUv).rgb * vTint.rgb;
  #endif
  float backlit = max(0.0, dot(-normal, sunDirection));
  #ifndef MAP_FOLIAGE_BAKED_TRANSMISSIVE_SHADOWS
    bakedSun = mapSunVisibility(bakedSun, backlit, normal);
  #endif
  vec3 light = backlit * sunColor * bakedSun;
  #ifdef MAP_FOLIAGE_PROBES
    if (actorProbeBoxCount > 0) light += sampleDirectionalActorProbe(mapWorldPosition(), -normal).rgb;
  #endif
  return light * transmissiveColor;
}
#endif
`;

// csgo_foliage uses the analytic split-sum fit and modulates the cubemap by
// visible direct and baked irradiance. AO attenuates specular and indirect
// diffuse. The cubemap adds specular without subtracting from baked diffuse.
export const FOLIAGE_REFLECTION_GLSL = `
#ifdef MAP_FOLIAGE_SURFACE
vec3 mapFoliageSunSpecular(vec3 normal, vec3 view, float roughness, vec3 f0) {
  vec3 halfVector = sunDirection + view;
  halfVector *= inversesqrt(max(dot(halfVector, halfVector), 1e-8));
  float noH = clamp(dot(normal, halfVector), -1.0, 1.0);
  float loH = max(dot(sunDirection, halfVector), 0.0);
  float alpha = roughness * roughness;
  float alpha2 = alpha * alpha;
  float distribution = 1.0 + noH * noH * (alpha2 - 1.0);
  return f0 * (alpha2 / max(distribution * distribution * loH * loH * (4.0 * roughness + 2.0), 1e-8));
}
#endif
#if defined(MAP_FOLIAGE_SURFACE) && defined(MAP_LOCAL_REFLECTION)
vec3 mapFoliageReflection(vec3 normal, vec3 view, float roughness, vec3 f0, vec3 direct, vec3 baked) {
  vec4 fit = roughness * vec4(-1.0, -0.0275, -0.572, 0.022) + vec4(1.0, 0.0425, 1.04, -0.04);
  float a004 = min(fit.x * fit.x, exp2(-9.28 * max(0.0, dot(normal, view)))) * fit.x + fit.y;
  vec2 ab = vec2(-1.04, 1.04) * a004 + fit.zw;
  vec3 reflectance = ab.x * f0 + ab.y;
  vec3 total = direct + baked;
  vec3 visibility = normalize(total + 0.001) * min(length(total), 1.75);
  vec3 bounceTint = 1.0 + 0.5 * normalize(baked + 0.001);
  vec3 ray = mapSpecularDirection(normal, view, roughness);
  return reflectance * sampleLocalReflection(mapWorldPosition(), ray, roughness) * visibility * bounceTint;
}
#endif
`;
