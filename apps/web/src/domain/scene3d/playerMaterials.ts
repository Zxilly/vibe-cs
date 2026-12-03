import {
  AdditiveBlending, Color, DoubleSide, FrontSide, Matrix3, MeshBasicMaterial, NormalBlending, Vector3, Vector4,
  type IUniform, type Texture,
} from 'three';

import type { SkinnedMaterial } from '../../data/playerAssetBinary';
import { MAP_ACTOR_PROBES, mapActorProbeUniforms } from './mapActorProbes';
import { DYNAMIC_POINT_LIGHT_GLSL, dynamicPointLightUniforms } from './combatEffects';
import { mapFogUniforms, mapLocalIblUniforms, type MapSceneObjects } from './mapSceneObjects';
import { MAP_FOG_GLSL, MAP_LOCAL_IBL_GLSL, TONEMAP } from './mapSceneShaders';
import { SURFACE_LIGHTING } from './surfaceLighting';

/** The ambient fill used by static map surfaces without probe data. */
const UNPROBED_AMBIENT = 0.5;

/** A separate set for each renderer, shared by its agents and weapon materials. */
export function playerLightingUniforms(pointLights = dynamicPointLightUniforms()) {
  return {
    mapOutputLinear: { value: false },
    toneCurve: { value: new Vector4() },
    toneRange: { value: new Vector4() },
    sunDirection: { value: new Vector3() },
    sunColor: { value: new Vector3() },
    ...mapActorProbeUniforms(),
    ...pointLights,
    atmosphere: { ...mapLocalIblUniforms(), ...mapFogUniforms() },
  };
}
export type PlayerLightingUniforms = ReturnType<typeof playerLightingUniforms>;

export function setPlayerAtmosphere(lighting: PlayerLightingUniforms, map: MapSceneObjects | null): void {
  for (const [name, uniform] of Object.entries({ ...mapLocalIblUniforms(map), ...mapFogUniforms(map) })) {
    lighting.atmosphere[name]!.value = uniform.value;
  }
}

/** The viewmodel renders in eye space but evaluates lighting in map space. */
export function viewmodelLightingUniforms() {
  return {
    viewmodelToWorld: { value: new Matrix3() },
    viewmodelWorldAnchor: { value: new Vector3() },
    viewmodelEye: { value: new Vector3() },
  };
}
export type ViewmodelLightingUniforms = ReturnType<typeof viewmodelLightingUniforms>;

const SURFACE_VARYINGS = `
#if defined(PLAYER_NORMAL) || defined(PLAYER_ROUGHNESS_METALNESS) || defined(PLAYER_OCCLUSION)
varying vec2 vPlayerSurfaceUv;
#endif
`;
const VERTEX_PARS = `${SURFACE_VARYINGS}
varying vec3 vPlayerNormal;
varying vec3 vActorPosition;
#ifdef PLAYER_VIEWMODEL
uniform mat3 viewmodelToWorld;
#endif
`;
const VERTEX_NORMAL = `
#include <worldpos_vertex>
#ifdef USE_SKINNING
  vPlayerNormal = mat3(modelMatrix) * objectNormal;
#else
  vPlayerNormal = mat3(modelMatrix) * normal;
#endif
#if defined(PLAYER_NORMAL) || defined(PLAYER_ROUGHNESS_METALNESS) || defined(PLAYER_OCCLUSION)
  vPlayerSurfaceUv = uv;
#endif
vActorPosition = (modelMatrix * vec4(transformed, 1.0)).xyz;
#ifdef PLAYER_VIEWMODEL
  vPlayerNormal = viewmodelToWorld * vPlayerNormal;
  vActorPosition = viewmodelToWorld * vActorPosition;
#endif
`;
const FRAGMENT_PARS = `${TONEMAP}${MAP_ACTOR_PROBES}${MAP_LOCAL_IBL_GLSL}${MAP_FOG_GLSL}${DYNAMIC_POINT_LIGHT_GLSL}
uniform vec3 sunDirection;
uniform vec3 sunColor;
#ifdef PLAYER_VIEWMODEL
uniform vec3 viewmodelWorldAnchor;
uniform vec3 viewmodelEye;
#endif
${SURFACE_VARYINGS}
#ifdef PLAYER_NORMAL
uniform sampler2D playerNormalMap;
#endif
#ifdef PLAYER_ROUGHNESS_METALNESS
uniform sampler2D playerRoughnessMetalness;
uniform vec2 playerMetalnessRange;
uniform float playerMetalnessTransitionBias;
#endif
#if defined(PLAYER_NORMAL) || defined(PLAYER_ROUGHNESS_METALNESS)
${SURFACE_LIGHTING}
#endif
#ifdef PLAYER_OCCLUSION
uniform sampler2D playerOcclusion;
#endif
#ifdef PLAYER_NAME_TAG
uniform sampler2D nameTagText;
uniform bool hasNameTagText;
#endif
#if defined(PLAYER_STAT_TRAK) || defined(PLAYER_STAT_TRAK_KNIFE)
uniform float statTrakCount;
#endif
varying vec3 vPlayerNormal;
varying vec3 vActorPosition;
`;
// A metal texture's alpha is metalness, never coverage.
const FRAGMENT_ALBEDO = `
#if defined(PLAYER_STAT_TRAK) || defined(PLAYER_STAT_TRAK_KNIFE)
  #ifdef USE_MAP
    // The native display encodes the digit slot 1..6 in the whole U coordinate.
    // Its fractional part points at that slot's atlas cell. The first atlas
    // column is blank, followed by columns 0..9.
    float slot = floor(vMapUv.x) - 1.0;
    float digit = mod(floor(statTrakCount / pow(10.0, 5.0 - slot)), 10.0);
    vec2 digitUV = vec2(fract(vMapUv.x) + (digit + 1.0 - slot) / 16.0, fract(vMapUv.y));
    diffuseColor *= texture2D(map, digitUV);
  #endif
#else
  #include <map_fragment>
#endif
#if defined(PLAYER_NAME_TAG) && defined(USE_MAP)
  if (hasNameTagText) {
    vec4 textColor = texture2D(nameTagText, fract(vMapUv));
    diffuseColor.rgb = mix(diffuseColor.rgb, textColor.rgb, textColor.a);
  }
#endif
#ifdef PLAYER_METAL
  float playerMetal = diffuseColor.a / opacity;
  diffuseColor.a = opacity;
#else
  float playerMetal = 0.0;
#endif
`;
const FRAGMENT_OUTPUT = `
vec3 playerNormal = normalize(vPlayerNormal);
#ifdef DOUBLE_SIDED
  playerNormal *= gl_FrontFacing ? 1.0 : -1.0;
#endif
#ifdef PLAYER_VIEWMODEL
  vec3 probePosition = viewmodelWorldAnchor;
  vec3 surfaceToEye = -vActorPosition;
  vec3 worldPosition = viewmodelEye + vActorPosition;
#else
  vec3 probePosition = vActorPosition;
  vec3 surfaceToEye = cameraPosition - vActorPosition;
  vec3 worldPosition = vActorPosition;
#endif
vec4 probe = hasActorProbes ? sampleActorProbe(probePosition) : vec4(vec3(sqrt(${UNPROBED_AMBIENT} / 4.0)), 1.0);
vec3 irradiance = actorProbeIrradiance(probe);
float occlusion = 1.0;
#ifdef PLAYER_OCCLUSION
  occlusion = texture2D(playerOcclusion, vPlayerSurfaceUv).PLAYER_OCCLUSION_CHANNEL;
#endif
float playerRoughness = 0.75;
#ifdef PLAYER_ROUGHNESS_METALNESS
  vec2 rm = texture2D(playerRoughnessMetalness, vPlayerSurfaceUv).rg;
  playerRoughness = rm.r;
  #ifndef PLAYER_METAL
    playerMetal = mix(playerMetalnessRange.x, playerMetalnessRange.y, rm.g);
  #endif
  vec3 direct = outgoingLight * pow(1.0 - playerMetal, playerMetalnessTransitionBias);
  const float dielectricF0 = 0.02;
#else
  vec3 direct = outgoingLight * (1.0 - playerMetal);
  const float dielectricF0 = 0.04;
#endif
#ifdef PLAYER_NORMAL
  vec3 normalTexel = texture2D(playerNormalMap, vPlayerSurfaceUv).rgb;
  #ifdef PLAYER_NORMAL_ROUGHNESS_IN_BLUE
    playerRoughness = normalTexel.b;
  #endif
  playerNormal = mappedSurfaceNormal(normalTexel.rg, vPlayerSurfaceUv, playerNormal, dFdx(vActorPosition), dFdy(vActorPosition));
#endif
float noL = max(dot(playerNormal, sunDirection), 0.0);
vec3 view = normalize(surfaceToEye);
vec3 f0 = mix(vec3(dielectricF0), outgoingLight, playerMetal);
#if defined(PLAYER_ROUGHNESS_METALNESS) || defined(PLAYER_NORMAL_ROUGHNESS_IN_BLUE)
  direct += surfaceSunSpecular(playerNormal, view, noL, playerRoughness, f0);
#endif
vec3 indirect = outgoingLight * irradiance;
if (mapHasLocalIbl || mapHasSky) {
  vec3 f = mapEnvironmentFresnel(f0, dot(playerNormal, view), playerRoughness);
  vec3 reflected = sampleLocalReflection(worldPosition, reflect(-view, playerNormal), playerRoughness);
  indirect = indirect * (1.0 - f) * (1.0 - playerMetal) + f * reflected;
}
vec3 pointLight = evaluateDynamicPointLights(worldPosition, playerNormal);
outgoingLight = indirect * occlusion + direct * sunColor * (noL * probe.a)
  + outgoingLight * (1.0 - playerMetal) * pointLight;
#ifdef PLAYER_STAT_TRAK
  // The regular module is a self-illuminated LED. The knife display is engraved.
  outgoingLight = max(outgoingLight, diffuseColor.rgb * 0.8);
#endif
#ifndef PLAYER_VIEWMODEL
  outgoingLight = applyMapFog(outgoingLight, worldPosition, cameraPosition);
#endif
outgoingLight = mapTonemap(outgoingLight);
#include <opaque_fragment>
`;

export type PlayerTextureLookup = (index: number, srgb: boolean) => Texture;

export function createPlayerMaterial(
  source: SkinnedMaterial, texture: PlayerTextureLookup, lighting: PlayerLightingUniforms, display?: Record<string, IUniform>,
  viewmodel?: ViewmodelLightingUniforms,
): MeshBasicMaterial {
  const blended = source.alpha === 'blend';
  const material = new MeshBasicMaterial({
    map: source.texture === null ? null : texture(source.texture, true),
    color: new Color(...source.tint),
    side: source.twoSided ? DoubleSide : FrontSide,
    transparent: blended,
    depthWrite: !blended,
    alphaTest: source.alpha === 'test' ? source.alphaCutoff : 0,
    blending: source.additive ? AdditiveBlending : NormalBlending,
  });
  material.defines = { PLAYER_ACTOR: '' };
  if (viewmodel !== undefined) material.defines['PLAYER_VIEWMODEL'] = '';
  if (source.metal === 'alpha') material.defines['PLAYER_METAL'] = '';
  if (display !== undefined && source.label !== null) {
    const define = { statTrak: 'PLAYER_STAT_TRAK', statTrakKnife: 'PLAYER_STAT_TRAK_KNIFE', nameTag: 'PLAYER_NAME_TAG' }[source.label];
    material.defines[define] = '';
  }
  const surfaceUniforms: Record<string, IUniform> = {};
  if (source.normal !== null) {
    material.defines['PLAYER_NORMAL'] = '';
    if (source.normalRoughnessInBlue) material.defines['PLAYER_NORMAL_ROUGHNESS_IN_BLUE'] = '';
    surfaceUniforms['playerNormalMap'] = { value: texture(source.normal, false) };
  }
  if (source.roughnessMetalness !== null) {
    material.defines['PLAYER_ROUGHNESS_METALNESS'] = '';
    surfaceUniforms['playerRoughnessMetalness'] = { value: texture(source.roughnessMetalness, false) };
    surfaceUniforms['playerMetalnessRange'] = { value: source.metalnessRange };
    surfaceUniforms['playerMetalnessTransitionBias'] = { value: source.metalnessTransitionBias };
  }
  if (source.occlusion !== null) {
    material.defines['PLAYER_OCCLUSION'] = '';
    material.defines['PLAYER_OCCLUSION_CHANNEL'] = source.occlusionChannel;
    surfaceUniforms['playerOcclusion'] = { value: texture(source.occlusion, false) };
  }
  material.onBeforeCompile = (shader) => {
    const { atmosphere, ...shared } = lighting;
    Object.assign(shader.uniforms, shared, atmosphere, display, surfaceUniforms, viewmodel);
    shader.vertexShader = VERTEX_PARS + shader.vertexShader.replace('#include <worldpos_vertex>', VERTEX_NORMAL);
    shader.fragmentShader = FRAGMENT_PARS + shader.fragmentShader
      .replace('#include <map_fragment>', FRAGMENT_ALBEDO)
      .replace('#include <opaque_fragment>', FRAGMENT_OUTPUT);
  };
  // One source; Three keys the variants by defines, skinning and map.
  material.customProgramCacheKey = () => 'player-actor';
  return material;
}
