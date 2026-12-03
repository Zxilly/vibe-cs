import {
  AdditiveBlending, Color, DoubleSide, FrontSide, Matrix3, Matrix4, MeshBasicMaterial, NormalBlending, Vector3, Vector4,
  type DepthTexture, type IUniform, type Texture,
} from 'three';

import type { SkinnedMaterial, SkinnedModel } from '../../data/playerAssetBinary';
import { DIRECTIONAL_ACTOR_PROBES, MAP_ACTOR_PROBES, mapActorProbeUniforms } from './mapActorProbes';
import { DYNAMIC_POINT_LIGHT_GLSL, dynamicPointLightUniforms } from './combatEffects';
import { MAP_BAKED_LOCAL_LIGHTS_GLSL, type createBakedLocalLightUniforms } from './mapLocalLights';
import { mapFogUniforms, mapLocalIblUniforms, type MapSceneObjects } from './mapSceneObjects';
import { ENVIRONMENT_BRDF, MAP_FOG_GLSL, MAP_LOCAL_IBL_GLSL, TONEMAP } from './mapSceneShaders';
import { SURFACE_LIGHTING } from './surfaceLighting';
import { povIronsightOpacity } from './povOptics';

type BakedLocalLightBindings = ReturnType<typeof createBakedLocalLightUniforms>['uniforms'];

/** A separate set for each renderer, shared by its agents and weapon materials. */
export function playerLightingUniforms(pointLights = dynamicPointLightUniforms()) {
  const bakedLocalLights: { source: BakedLocalLightBindings | null } = { source: null };
  return {
    mapOutputLinear: { value: false },
    toneCurve: { value: new Vector4() },
    toneRange: { value: new Vector4() },
    sunDirection: { value: new Vector3() },
    sunColor: { value: new Vector3() },
    brdfLut: { value: null as Texture | null },
    hasPlayerBrdf: { value: false },
    ...mapActorProbeUniforms(),
    ...pointLights,
    bakedLocalLights,
    mapLocalLightData: { get value() { return bakedLocalLights.source?.mapLocalLightData.value ?? null; } },
    mapLocalLightCount: { get value() { return bakedLocalLights.source?.mapLocalLightCount.value ?? 0; } },
    atmosphere: { ...mapLocalIblUniforms(), ...mapFogUniforms() },
  };
}
export type PlayerLightingUniforms = ReturnType<typeof playerLightingUniforms>;

/** Bind the map's active selection for both world actors and viewmodels. */
export function setPlayerBakedLocalLights(lighting: PlayerLightingUniforms, lights: BakedLocalLightBindings | null): void {
  lighting.bakedLocalLights.source = lights;
}

export function setPlayerAtmosphere(lighting: PlayerLightingUniforms, map: MapSceneObjects | null): void {
  lighting.brdfLut.value = map?.environmentBrdf ?? null;
  lighting.hasPlayerBrdf.value = lighting.brdfLut.value !== null;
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
    viewmodelSunShadow: { value: null as DepthTexture | null },
    viewmodelSunMatrix: { value: new Matrix4() },
    viewmodelSunBias: { value: 0 },
    hasViewmodelSunShadow: { value: false },
  };
}
export type ViewmodelLightingUniforms = ReturnType<typeof viewmodelLightingUniforms>;

const SURFACE_UV = 'defined(PLAYER_NORMAL) || defined(PLAYER_ROUGHNESS_METALNESS) || defined(PLAYER_OCCLUSION) || defined(PLAYER_ANISOTROPY) || defined(PLAYER_SKIN) || defined(PLAYER_STICKER_FINISH) || defined(PLAYER_EYES)';
const SURFACE_VARYINGS = `
#if ${SURFACE_UV}
varying vec2 vPlayerSurfaceUv;
#endif
#ifdef PLAYER_EYES
varying vec4 vPlayerEyeCenter;
varying vec3 vPlayerEyeForward;
varying vec3 vPlayerEyeUp;
#endif
#ifdef PLAYER_SPHERICAL_ANISOTROPY
varying vec3 vPlayerSphericalTangent;
#endif
`;
const VERTEX_PARS = `${SURFACE_VARYINGS}
varying vec3 vPlayerNormal;
varying vec3 vActorPosition;
#ifdef PLAYER_EYES
uniform mat4 playerEyeBind[3];
uniform vec3 playerEyeBones;
uniform vec2 playerWalleye;
#endif
#ifdef PLAYER_SPHERICAL_ANISOTROPY
uniform vec4 playerSphericalAnisotropy;
#endif
#ifdef PLAYER_VIEWMODEL
uniform mat3 viewmodelToWorld;
uniform mat4 viewmodelSunMatrix;
varying vec4 vViewmodelSun;
#endif
`;
const VERTEX_NORMAL = `
#include <worldpos_vertex>
#ifdef USE_SKINNING
  vPlayerNormal = transpose(mat3(viewMatrix)) * transformedNormal;
#else
  vPlayerNormal = transpose(mat3(viewMatrix)) * (normalMatrix * normal);
#endif
#if ${SURFACE_UV}
  vPlayerSurfaceUv = uv;
#endif
vActorPosition = (modelMatrix * vec4(transformed, 1.0)).xyz;
#ifdef PLAYER_SPHERICAL_ANISOTROPY
  vec3 projected = cross(playerSphericalAnisotropy.xyz, normal);
  float angle = playerSphericalAnisotropy.w;
  if (angle != 0.0) projected = mix(cross(projected, normal), sign(angle) * projected, abs(angle));
  #ifdef USE_SKINNING
    projected = mat3(skinMatrix) * projected;
  #endif
  vPlayerSphericalTangent = mat3(modelMatrix) * projected;
#endif
#if defined(PLAYER_EYES) && defined(USE_SKINNING)
  vec3 fromLeft = position - playerEyeBind[0][3].xyz;
  vec3 fromRight = position - playerEyeBind[1][3].xyz;
  bool leftEye = dot(fromLeft, fromLeft) <= dot(fromRight, fromRight);
  mat4 eye = leftEye
    ? modelMatrix * getBoneMatrix(playerEyeBones.x) * playerEyeBind[0]
    : modelMatrix * getBoneMatrix(playerEyeBones.y) * playerEyeBind[1];
  vPlayerEyeCenter = vec4(eye[3].xyz, length(eye[0].xyz));
  vPlayerEyeForward = normalize(eye[0].xyz);
  vPlayerEyeUp = normalize(eye[2].xyz);
  if (playerEyeBones.z >= 0.0) {
    vec3 goal = (modelMatrix * getBoneMatrix(playerEyeBones.z) * playerEyeBind[2][3]).xyz;
    vec3 gaze = normalize(goal - vPlayerEyeCenter.xyz);
    float angle = radians(leftEye ? playerWalleye.x : playerWalleye.y);
    gaze = normalize(gaze * cos(angle) + cross(vPlayerEyeUp, gaze) * sin(angle));
    vec3 side = normalize(cross(gaze, vPlayerEyeUp));
    vPlayerEyeUp = cross(side, gaze);
    vPlayerEyeForward = gaze;
  }
#endif
#ifdef PLAYER_VIEWMODEL
  vViewmodelSun = viewmodelSunMatrix * vec4(vActorPosition, 1.0);
  vPlayerNormal = viewmodelToWorld * vPlayerNormal;
  vActorPosition = viewmodelToWorld * vActorPosition;
  #ifdef PLAYER_SPHERICAL_ANISOTROPY
    vPlayerSphericalTangent = viewmodelToWorld * vPlayerSphericalTangent;
  #endif
  #ifdef PLAYER_EYES
    vPlayerEyeCenter.xyz = viewmodelToWorld * vPlayerEyeCenter.xyz;
    vPlayerEyeForward = viewmodelToWorld * vPlayerEyeForward;
    vPlayerEyeUp = viewmodelToWorld * vPlayerEyeUp;
  #endif
#endif
`;
const STICKER_FINISH = `
#ifdef PLAYER_STICKER_FINISH
uniform highp sampler2DArray playerStickerData;
uniform highp sampler2DArray playerStickerColour;
uniform vec2 playerStickerProjectionSize;
const vec3 stickerLuma = vec3(0.2125, 0.7154, 0.0721);

vec4 stickerPoint(highp sampler2DArray image, vec2 uv, vec2 size, int layer) {
  return texelFetch(image, ivec3(ivec2(fract(uv) * size), layer), 0);
}

vec2 stickerArraySize(highp sampler2DArray image) {
  return vec2(textureSize(image, 0).xy);
}

vec4 stickerProjection(int layer, vec2 uv) {
  vec2 scale = playerStickerProjectionSize / stickerArraySize(playerStickerData);
  return textureGrad(playerStickerData, vec3(fract(uv) * scale, float(layer)),
                     dFdx(uv) * scale * 0.5, dFdy(uv) * scale * 0.5);
}

vec3 stickerFit(vec3 rgb, vec3 levels, float boost, float boostFactor) {
  float luma = dot(clamp(rgb * boost, 0.0, 1.0), stickerLuma);
  vec3 hue = normalize(max(vec3(0.0003), rgb)) * 1.06;
  float brightness = pow(max(rgb.x, max(rgb.y, rgb.z)) * boost, levels.y);
  vec3 fitted = max(hue * (levels.x * 1.732 / (length(hue) * dot(hue, stickerLuma))),
                    hue * mix(levels.x, levels.z, clamp(brightness, 0.0, 1.0)));
  fitted = mix(fitted, min(levels.zzz, fitted + luma * boost), max(0.0, boost - 1.0) * boostFactor);
  return mix(levels.xxx, fitted, sqrt(smoothstep(0.0003, levels.x, luma)));
}

// csgo_weapon Vulkan 200-0. RGB in the projected layer is premultiplied
// by surviving sticker coverage so the coordinates filter at decal edges.
vec3 stickerHolo(int layer, vec2 uv, vec3 view, vec3 n, vec3 lightAxis,
                 vec4 levelsBoost, vec4 sizeAndFit) {
  vec4 pointMask = stickerPoint(playerStickerData, uv, playerStickerProjectionSize, layer);
  vec4 filteredMask = stickerProjection(layer, uv);
  float interpolation = pointMask.r > 0.0 ? pointMask.a / pointMask.r : 1.0;
  vec3 mask = mix(pointMask.rgb, filteredMask.rgb, interpolation);
  vec2 spectrumUv = mask.gb / max(mask.r, 1e-6);
  spectrumUv.x += dot(view, n) + dot(view, lightAxis);
  vec2 spectrumSize = sizeAndFit.xy;
  vec2 scaled = spectrumUv * spectrumSize / stickerArraySize(playerStickerColour);
  vec2 wrapped = fract(spectrumUv);
  if (sizeAndFit.w > 0.0) {
    float halfTexel = 0.5 / spectrumSize.y;
    wrapped.y = clamp(spectrumUv.y, halfTexel, 1.0 - halfTexel);
  }
  wrapped *= spectrumSize / stickerArraySize(playerStickerColour);
  // Wrap the lookup inside its layer while keeping the original derivatives.
  vec3 filtered = textureGrad(playerStickerColour, vec3(wrapped, float(layer)),
                              dFdx(scaled) * 0.5, dFdy(scaled) * 0.5).rgb;
  vec3 rgb = mix(stickerPoint(playerStickerColour, spectrumUv, spectrumSize, layer).rgb, filtered, interpolation);
  return clamp(stickerFit(rgb, levelsBoost.xyz, levelsBoost.w, sizeAndFit.z), 0.0, 1.0) * mask.r;
}

vec3 stickerFlakeNormal(vec2 rg) {
  vec2 xy = vec2(rg.r + rg.g - 1.003921627998352, rg.r - rg.g);
  return normalize(vec3(xy, 1.0 - abs(xy.x) - abs(xy.y)));
}

vec3 stickerGlint(vec3 view, vec3 n) {
  vec3 wave = sin(reflect(view, n) * 12.0);
  vec3 peak = max(vec3(0.0), wave - 0.9900000095367432) * 100.0000991821289;
  float dark = pow(dot(clamp(-wave, 0.0, 1.0), stickerLuma), 4.0);
  float middle = dot(clamp(0.1499999761581421 - wave, 0.0, 1.0), stickerLuma) * 0.25;
  return dark + middle + (peak + pow(peak.yzx, vec3(4.0))) * 3.0;
}

vec3 stickerGlitter(int layer, int flakeLayer, vec2 uv, vec3 view, vec3 n, vec3 position,
                    vec4 levelsBoost, vec4 flakeSizeScaleFit, vec2 colourSize) {
  vec4 mask = stickerProjection(layer, uv);
  vec2 stickerUv = mask.gb / max(mask.r, 1e-6);
  float scale = flakeSizeScaleFit.z;
  vec2 flakeSize = flakeSizeScaleFit.xy;
  vec4 first = stickerPoint(playerStickerData, stickerUv * scale, flakeSize, flakeLayer);
  vec2 secondUv = fract((stickerUv + 0.5) * scale) * flakeSize / stickerArraySize(playerStickerData);
  vec4 second = textureLod(playerStickerData, vec3(secondUv, float(flakeLayer)), 0.0);
  vec2 colourUv = stickerUv * colourSize / stickerArraySize(playerStickerColour);
  vec3 rgb = texture(playerStickerColour, vec3(colourUv, float(layer)), -1.0).rgb;
  vec2 dxUv = dFdx(stickerUv), dyUv = dFdy(stickerUv);
  vec3 tangent = dFdx(position) * dyUv.y - dFdy(position) * dxUv.y;
  float handedness = sign(dxUv.x * dyUv.y - dxUv.y * dyUv.x);
  if (mask.r == 0.0 || dot(tangent, tangent) == 0.0 || handedness == 0.0) return vec3(0.0);
  tangent = normalize(tangent) * handedness;
  mat3 tbn = mat3(tangent, cross(n, tangent) * handedness, n);
  vec3 firstNormal = stickerFlakeNormal(first.rg);
  vec3 a = stickerGlint(view, normalize(tbn * (firstNormal * firstNormal.z))) * first.a;
  vec3 b = stickerGlint(view, normalize(tbn * stickerFlakeNormal(second.rg))) * second.a;
  if (flakeSizeScaleFit.w > 0.0) rgb = stickerFit(rgb, levelsBoost.xyz, 1.0, 0.0);
  return max(a, b) * rgb * levelsBoost.w * mask.r;
}
#endif
`;
const VIEWMODEL_PCF_TAPS = 12;
const viewmodelPcf = Array.from({ length: VIEWMODEL_PCF_TAPS }, (_, index) => {
  const radius = Math.sqrt((index + 0.5) / VIEWMODEL_PCF_TAPS);
  const angle = index * Math.PI * (3 - Math.sqrt(5));
  const x = (radius * Math.cos(angle)).toFixed(6);
  const y = (radius * Math.sin(angle)).toFixed(6);
  return `sampleViewmodelShadow(uvz, texel, slope, bias, disk * vec2(${x}, ${y}))`;
}).join(' +\n    ');
const FRAGMENT_PARS = `${TONEMAP}${MAP_ACTOR_PROBES}${DIRECTIONAL_ACTOR_PROBES}${MAP_LOCAL_IBL_GLSL}${MAP_FOG_GLSL}${DYNAMIC_POINT_LIGHT_GLSL}${MAP_BAKED_LOCAL_LIGHTS_GLSL}
${STICKER_FINISH}
varying vec3 vPlayerNormal;
varying vec3 vActorPosition;
uniform vec3 sunDirection;
uniform vec3 sunColor;
#ifdef PLAYER_DISTANCE_CONTRAST
uniform vec4 playerDistanceContrast; // Average albedo RGB and exposure floor.
#endif
#ifdef PLAYER_EYES
uniform sampler2D playerEyeAlbedo;
uniform sampler2D playerEyeMask;
uniform vec4 playerEyeShape; // Radius, iris size, pupil size, hue angle.
uniform float playerEyeSaturation;
#endif
#ifdef PLAYER_SHEEN
uniform vec4 playerSheen;
#endif
#ifdef PLAYER_WEAPON
uniform float playerMetalnessTransitionBias;
${ENVIRONMENT_BRDF}
#endif
uniform bool hasPlayerBrdf;
uniform sampler2D brdfLut;
#ifdef PLAYER_VIEWMODEL
uniform vec3 viewmodelWorldAnchor;
uniform vec3 viewmodelEye;
uniform highp sampler2DShadow viewmodelSunShadow;
uniform float viewmodelSunBias;
uniform bool hasViewmodelSunShadow;
varying vec4 vViewmodelSun;

float sampleViewmodelShadow(vec3 uvz, vec2 texel, vec2 slope, float bias, vec2 offset) {
  vec2 uv = uvz.xy + offset * texel;
  return textureLod(viewmodelSunShadow, vec3(uv, uvz.z + dot(slope, offset) - bias), 0.0);
}

float viewmodelSunVisibility(float geometricNoL) {
  if (!hasViewmodelSunShadow) return 1.0;
  vec3 uvz = vViewmodelSun.xyz / vViewmodelSun.w * 0.5 + 0.5;
  vec3 dx = dFdx(uvz);
  vec3 dy = dFdy(uvz);
  if (any(lessThan(uvz, vec3(0.0))) || any(greaterThan(uvz, vec3(1.0)))) return 1.0;
  float det = dx.x * dy.y - dx.y * dy.x;
  vec2 depthGradient = vec2(dx.z * dy.y - dx.y * dy.z, dx.x * dy.z - dx.z * dy.x);
  depthGradient = abs(det) > 1e-10 ? depthGradient / det : vec2(0.0);
  if (geometricNoL <= 0.0) return 1.0;
  vec2 texel = 1.0 / vec2(textureSize(viewmodelSunShadow, 0));
  vec2 slopeLimit = vec2(4.0 * viewmodelSunBias);
  vec2 slope = clamp(depthGradient * texel, -slopeLimit, slopeLimit);
  float bias = 0.12 * viewmodelSunBias + 0.5 * dot(abs(slope), vec2(1.0));
  float rotation = 6.2831853 * fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
  vec2 axis = 2.5 * vec2(cos(rotation), sin(rotation));
  mat2 disk = mat2(axis, vec2(-axis.y, axis.x));
  return (${viewmodelPcf}) / ${VIEWMODEL_PCF_TAPS}.0;
}
#endif
${SURFACE_VARYINGS}
#ifdef PLAYER_NORMAL
uniform sampler2D playerNormalMap;
#endif
#ifdef PLAYER_ROUGHNESS_METALNESS
uniform sampler2D playerRoughnessMetalness;
uniform vec2 playerMetalnessRange;
#endif
#ifdef PLAYER_NORMAL
${SURFACE_LIGHTING}
#endif
#ifdef PLAYER_ANISOTROPY
uniform sampler2D playerAnisotropicGloss;

float playerAnisotropicGgx(vec2 roughness, vec3 h, vec3 n, vec3 geometricNormal) {
  vec2 du = dFdx(vPlayerSurfaceUv);
  vec2 dv = dFdy(vPlayerSurfaceUv);
  float orientation = du.x * dv.y - du.y * dv.x;
  vec3 tangent = dFdx(vActorPosition) * dv.y - dFdy(vActorPosition) * du.y;
  #ifdef PLAYER_SPHERICAL_ANISOTROPY
    if (dot(vPlayerSphericalTangent, vPlayerSphericalTangent) > 1e-10) {
      tangent = vPlayerSphericalTangent;
      orientation = 1.0;
    }
  #endif
  vec3 bitangent = cross(geometricNormal, tangent);
  tangent = cross(bitangent, n) * sign(orientation);
  vec2 alpha = max(roughness * roughness, vec2(1e-4));
  if (dot(tangent, tangent) < 1e-10 || orientation == 0.0) return -1.0;
  tangent = normalize(tangent);
  bitangent = cross(n, tangent);
  vec3 hLocal = vec3(dot(h, tangent) / alpha.x, dot(h, bitangent) / alpha.y, dot(h, n));
  float denominator = dot(hLocal, hLocal);
  return 1.0 / max(denominator * denominator * alpha.x * alpha.y, 1e-4);
}
#endif
#ifdef PLAYER_SKIN
uniform sampler2D playerSssMask;
uniform sampler2D playerDiffuseFalloff;
uniform float playerCurvatureScale;
uniform vec3 playerNormalSoftness;

vec3 playerSkinDiffuse(vec3 n, vec3 geometricNormal, vec3 light, float noL, float mask) {
  vec3 dnx = dFdx(geometricNormal), dny = dFdy(geometricNormal);
  vec3 dpx = dFdx(vActorPosition), dpy = dFdy(vActorPosition);
  float curvature = sqrt((dot(dnx, dnx) + dot(dny, dny)) / max(dot(dpx, dpx) + dot(dpy, dpy), 1e-10));
  curvature = clamp((curvature * playerCurvatureScale - 0.0254) / (2.54 - 0.0254), 0.0, 1.0);
  float softNoL = dot(geometricNormal, light);
  float scatter = clamp(1.0 - softNoL, 0.0, 1.0);
  vec3 softness = mix(playerNormalSoftness, vec3(1.0), scatter * scatter);
  vec3 diffuse;
  #pragma unroll_loop_start
  for (int i = 0; i < 3; i++) {
    diffuse[i] = max(0.0, dot(normalize(mix(n, geometricNormal, softness[i])), light));
  }
  #pragma unroll_loop_end
  vec2 warpUv = vec2(softNoL * 0.5 + 0.5, curvature);
  vec2 halfTexel = 0.5 / vec2(textureSize(playerDiffuseFalloff, 0));
  vec3 falloff = textureLod(playerDiffuseFalloff, clamp(warpUv, halfTexel, 1.0 - halfTexel), 0.0).rgb;
  return mix(vec3(noL), clamp(diffuse + falloff * 0.5 - 0.25, 0.0, 1.0), mask);
}
#endif
#if defined(PLAYER_OCCLUSION) && !defined(PLAYER_PACKED_SURFACE)
uniform sampler2D playerOcclusion;
#endif
#ifdef PLAYER_NAME_TAG
uniform sampler2D nameTagText;
uniform bool hasNameTagText;
#endif
#if defined(PLAYER_STAT_TRAK) || defined(PLAYER_STAT_TRAK_KNIFE)
uniform float statTrakCount;
#endif
vec3 playerFresnel(vec3 f0, float cosine) {
  return mix(f0, vec3(1.0), pow(1.0 - cosine, 5.0));
}

// csgo_character / csgo_weapon Vulkan 0-0, environment BRDF slice 1.
vec3 playerEnvironmentBrdf(vec3 f0, float noV, float roughness, float cloth, vec3 normal, vec3 view,
                           out vec3 diffuseWeight) {
  if (!hasPlayerBrdf) {
    vec3 fallback = mapEnvironmentFresnel(f0, noV, roughness);
    diffuseWeight = 1.0 - fallback;
    return fallback;
  }
  vec2 uv = vec2(roughness, sqrt(1.0 - noV)) * 0.984375 + 0.0078125;
  vec2 endpoints = textureLod(brdfLut, uv, 0.0).rg;
  vec3 single = mix(vec3(endpoints.x), vec3(endpoints.y), f0);
  if (cloth > 0.0) {
    float noH = dot(normalize(view + normal), view);
    float roughnessTerm = max(roughness * roughness, 1e-5);
    float cosine = clamp(noV + 0.001, 0.0, 1.0);
    float clothEnvironment = (2.0 + 1.0 / roughnessTerm)
      * pow(max(0.0, 1.0 - noH * noH), 0.5 / roughnessTerm)
      / ((1.0 + cosine) - cosine) * 0.12499991804361343;
    single = mix(single, f0 * clothEnvironment, cloth);
  }
  float missing = 1.0 - endpoints.y;
  vec3 average = f0 + (1.0 - f0) * 0.0476190485060215;
  vec3 multiple = ((single * average) / (1.0 - average * missing)) * missing;
  diffuseWeight = mix(vec3(1.0), 1.0 - (single + multiple), 1.0 - cloth);
  return single + multiple * (1.0 - cloth);
}

float computeSpecularAO(float noV, float ao, float roughness) {
  return clamp(pow(noV + ao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ao, 0.0, 1.0);
}

// csgo_character Vulkan 0-0, direct cloth lobe at the light/view half angle.
float playerDirectCloth(float noH, float noL, float noV, float roughness) {
  float roughnessTerm = max(roughness * roughness, 1e-5);
  float cosine = clamp(noV + 0.001, 0.0, 1.0);
  return (2.0 + 1.0 / roughnessTerm) * pow(max(0.0, 1.0 - noH * noH), 0.5 / roughnessTerm)
    / (noL + cosine - noL * cosine) * 0.12499991804361343 * noL;
}

float playerGgxDistribution(float noH, float roughness) {
  float alpha = max(roughness * roughness, 1e-4);
  float a = noH * alpha;
  float d = min(alpha / (1.0 - noH * noH + a * a), 453.5);
  return d * d;
}

float playerGgxVisibility(float noL, float noV, float roughness) {
  float k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
  return 0.25 / max(mix(noL, 1.0, k) * mix(noV, 1.0, k), 1e-4);
}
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
  vec3 probePosition = actorProbeBoxCount > 0 ? viewmodelEye : viewmodelWorldAnchor;
  vec3 surfaceToEye = -vActorPosition;
  vec3 worldPosition = viewmodelEye + vActorPosition;
#else
  vec3 probePosition = vActorPosition;
  vec3 surfaceToEye = cameraPosition - vActorPosition;
  vec3 worldPosition = vActorPosition;
#endif
vec3 geometricNormal = playerNormal;
float occlusion = 1.0;
#if defined(PLAYER_OCCLUSION) && !defined(PLAYER_PACKED_SURFACE)
  occlusion = texture2D(playerOcclusion, vPlayerSurfaceUv).PLAYER_OCCLUSION_CHANNEL;
#endif
float playerRoughness = 0.75;
float cloth = 0.0;
#ifdef PLAYER_ROUGHNESS_METALNESS
  vec4 rm = texture2D(playerRoughnessMetalness, vPlayerSurfaceUv);
  playerRoughness = rm.r;
  #ifndef PLAYER_METAL
    playerMetal = mix(playerMetalnessRange.x, playerMetalnessRange.y, rm.g);
  #endif
  #ifdef PLAYER_PACKED_SURFACE
    occlusion = rm.b;
    cloth = rm.a;
  #endif
#endif
#ifdef PLAYER_NORMAL
  vec3 normalTexel = texture2D(playerNormalMap, vPlayerSurfaceUv).rgb;
  #ifdef PLAYER_NORMAL_ROUGHNESS_IN_BLUE
    playerRoughness = normalTexel.b;
  #endif
  playerNormal = mappedSurfaceNormal(normalTexel.rg, vPlayerSurfaceUv, playerNormal, dFdx(vActorPosition), dFdy(vActorPosition));
#endif
vec3 albedo = outgoingLight;
vec3 view = normalize(surfaceToEye);
vec3 stickerSelfIllumination = vec3(0.0);
/* sticker finishes */
#ifdef PLAYER_EYES
  float eyeMask = texture2D(playerEyeMask, vPlayerSurfaceUv, -0.5).g;
  vec3 eyeView = normalize(surfaceToEye);
  vec3 eyeOffset = vActorPosition + surfaceToEye - vPlayerEyeCenter.xyz;
  float eyeRadius = playerEyeShape.x * vPlayerEyeCenter.w;
  float projection = dot(eyeOffset, eyeView);
  float discriminant = projection * projection - dot(eyeOffset, eyeOffset) + eyeRadius * eyeRadius;
  float intersection = projection - sqrt(max(discriminant, 0.0));
  if (eyeMask > 0.0 && discriminant > 0.0 && intersection > 0.0) {
    vec3 sphereNormal = normalize(eyeOffset - intersection * eyeView);
    vec3 eyeForward = normalize(vPlayerEyeForward);
    vec3 eyeUp = normalize(vPlayerEyeUp);
    vec3 eyeRight = normalize(cross(eyeUp, eyeForward));
    vec2 iris = vec2(dot(sphereNormal, eyeRight), -dot(sphereNormal, eyeUp));
    float radial = length(iris);
    iris *= mix(2.0 - playerEyeShape.y, 1.0, radial);
    vec4 eyeTexel = texture2D(playerEyeAlbedo, 0.5 + 0.5 * iris, -0.5);
    const vec3 grayAxis = vec3(0.577350269);
    float angle = playerEyeShape.w;
    vec3 rotated = eyeTexel.rgb * cos(angle) + cross(grayAxis, eyeTexel.rgb) * sin(angle)
      + grayAxis * dot(grayAxis, eyeTexel.rgb) * (1.0 - cos(angle));
    vec3 irisColor = mix(eyeTexel.rgb, rotated, eyeTexel.a);
    float gray = dot(irisColor, vec3(0.2125, 0.7154, 0.0721));
    irisColor = mix(irisColor, mix(vec3(gray), irisColor, playerEyeSaturation), eyeTexel.a);
    float pupil = smoothstep(playerEyeShape.z, playerEyeShape.z + 0.03, radial);
    float facing = dot(eyeForward, sphereNormal);
    float coverage = eyeMask * smoothstep(0.1, 0.3, facing);
    albedo = mix(albedo, irisColor * pupil * max(facing, 0.0), coverage);
    vec3 cornea = normalize(sphereNormal - 0.5 * eyeForward);
    vec3 eyeNormal = normalize(mix(sphereNormal, cornea, eyeTexel.a));
    playerNormal = normalize(mix(playerNormal, eyeNormal, sqrt(coverage)));
  }
#endif
vec2 roughnessAxes = vec2(playerRoughness);
#ifdef PLAYER_ANISOTROPY
  roughnessAxes = texture2D(playerAnisotropicGloss, vPlayerSurfaceUv).rg;
#endif
// Source 2 floors the authored roughness by the interpolated normal variance.
vec3 normalDx = dFdx(geometricNormal), normalDy = dFdy(geometricNormal);
float geometricRoughness = pow(clamp(max(dot(normalDx, normalDx), dot(normalDy, normalDy)), 0.0, 1.0), 0.333);
roughnessAxes = max(roughnessAxes, vec2(geometricRoughness));
playerRoughness = dot(roughnessAxes, vec2(0.5));
vec4 probe = evaluateDirectionalActorProbe(probePosition, playerNormal);
#ifdef PLAYER_SKIN
  // The green mask gates the direct skin lookup. The ambient probe uses the
  // material's per-channel normal softness across the skin surface.
  float skinMask = texture2D(playerSssMask, vPlayerSurfaceUv).g;
  #pragma unroll_loop_start
  for (int i = 0; i < 3; i++) {
    {
      float softness = playerNormalSoftness[i];
      #ifndef PLAYER_VIEWMODEL
        softness *= skinMask;
      #endif
      if (softness > 0.0) {
        vec3 ambientNormal = normalize(mix(playerNormal, geometricNormal, softness));
        probe[i] = evaluateDirectionalActorProbe(probePosition, ambientNormal)[i];
      }
    }
  }
  #pragma unroll_loop_end
#endif
float noL = clamp(dot(playerNormal, sunDirection), 0.0, 1.0);
float noV = clamp(dot(playerNormal, view), 0.0, 1.0);
// csgo_weapon.frag.slang uses the VMAT's diffuse transition and a 2% dielectric.
#ifdef PLAYER_WEAPON
  vec3 baseDiffuse = albedo * pow(max(1.0 - playerMetal, 0.0), playerMetalnessTransitionBias);
  vec3 dielectric = vec3(0.02);
#else
  vec3 baseDiffuse = albedo * (1.0 - playerMetal);
  #ifdef PLAYER_SHEEN
    vec3 sheen = clamp(sqrt(max(albedo, vec3(0.0))) * playerSheen.rgb * playerSheen.a, 0.0, 1.0);
  #else
    vec3 sheen = min(sqrt(max(albedo, vec3(0.0))) * 0.667, vec3(1.0));
  #endif
  vec3 dielectric = mix(vec3(0.04), sheen, cloth);
#endif
vec3 f0 = mix(dielectric, albedo, playerMetal);
vec3 diffuseWeight;
vec3 indirectFresnel = playerEnvironmentBrdf(f0, noV, playerRoughness, cloth, playerNormal, view, diffuseWeight);
#ifdef PLAYER_WEAPON
  vec3 indirect = baseDiffuse * diffuseWeight * probe.rgb * occlusion;
  if (mapHasLocalIbl || mapHasSky) {
    vec3 ray = mapSpecularDirection(playerNormal, view, playerRoughness);
    vec3 radiance = sampleLocalReflection(worldPosition, ray, sqrt(playerRoughness));
    #ifdef PLAYER_VIEWMODEL
      if (mapHasLocalIbl && actorProbeBoxCount > 0) {
        // The native shader normalizes the captured reflection against baked
        // irradiance. Approximate the unavailable normalization SH with the
        // broadest environment mip in the ambient-normal direction.
        const vec3 luma = vec3(0.2126, 0.7152, 0.0722);
        float capturedIrradiance = dot(sampleLocalReflection(worldPosition, playerNormal, 1.0), luma);
        float directionalIrradiance = dot(probe.rgb, luma);
        float maxGain = mix(1.0, 3.0, clamp((playerRoughness - 0.2) / 0.8, 0.0, 1.0));
        radiance *= min(directionalIrradiance / max(capturedIrradiance, 0.01), maxGain);
      }
    #endif
    indirect += indirectFresnel * radiance * occlusion;
  }
#else
vec3 indirect = baseDiffuse * diffuseWeight * probe.rgb * occlusion;
if (mapHasLocalIbl || mapHasSky) {
  vec3 reflected = sampleLocalReflection(worldPosition, reflect(-view, playerNormal), sqrt(playerRoughness));
  indirect += indirectFresnel * reflected * computeSpecularAO(noV, occlusion, playerRoughness);
}
#endif
vec3 direct = vec3(0.0);
float visibility = probe.a;
#ifdef PLAYER_VIEWMODEL
  visibility *= viewmodelSunVisibility(clamp(dot(geometricNormal, sunDirection), 0.0, 1.0));
#endif
vec3 halfVector = sunDirection + view;
halfVector *= inversesqrt(max(dot(halfVector, halfVector), 1e-8));
float noH = clamp(dot(playerNormal, halfVector), 0.0, 1.0);
float distribution = playerGgxDistribution(noH, playerRoughness);
#ifdef PLAYER_ANISOTROPY
  float anisotropic = playerAnisotropicGgx(roughnessAxes, halfVector, playerNormal, geometricNormal);
  if (anisotropic >= 0.0) distribution = anisotropic;
#endif
vec3 diffuseSun = vec3(noL);
#ifdef PLAYER_SKIN
  diffuseSun = playerSkinDiffuse(playerNormal, geometricNormal, sunDirection, noL, skinMask);
#endif
if (visibility > 0.0) {
  vec3 fresnel = playerFresnel(f0, clamp(dot(view, halfVector), 0.0, 1.0));
  float ndfVis = distribution * playerGgxVisibility(noL, noV, max(roughnessAxes.x, roughnessAxes.y));
  if (cloth > 0.0) {
    ndfVis = mix(ndfVis, playerDirectCloth(dot(playerNormal, halfVector), noL, noV, playerRoughness), cloth);
  }
  #ifdef PLAYER_WEAPON
    // Source 2 evaluates the direct GGX lobe without 1/pi and restores
    // roughness-dependent specular energy after lighting.
    float roughnessSum = roughnessAxes.x + roughnessAxes.y;
    float roughnessSum2 = roughnessSum * roughnessSum;
    vec3 compensation = 1.0 + f0 * (0.125 * roughnessSum2 * roughnessSum2 * noV);
    direct = (baseDiffuse * diffuseSun + fresnel * ndfVis * noL * compensation * occlusion) * (sunColor * visibility);
  #elif defined(PLAYER_VIEWMODEL) && defined(PLAYER_SKIN)
    // The skin falloff is the direct diffuse response. Fresnel belongs to GGX.
    direct = (baseDiffuse * diffuseSun + fresnel * ndfVis * noL) * (sunColor * visibility);
  #else
    direct = (baseDiffuse * (1.0 - fresnel) * diffuseSun + fresnel * ndfVis * noL) * (sunColor * visibility);
  #endif
}
vec3 pointLight = evaluateDynamicPointLights(worldPosition, playerNormal);
#if defined(PLAYER_VIEWMODEL) && defined(PLAYER_WEAPON)
  // The shared point-light buffer holds the environmental muzzle bounce.
  // The receiver's material occlusion limits that fill in its recesses.
  pointLight *= occlusion;
#endif
vec3 localDiffuse, localSpecular;
// Actors have sun visibility in their probe atlas but no local-light shadow channels.
mapBakedLocalLights(worldPosition, playerNormal, view, playerRoughness, f0, vec4(0.0), localDiffuse, localSpecular);
#ifdef PLAYER_WEAPON
  localSpecular *= occlusion;
#endif
outgoingLight = indirect + direct + baseDiffuse * (pointLight + localDiffuse) + localSpecular + stickerSelfIllumination;
#if defined(PLAYER_DISTANCE_CONTRAST) && !defined(PLAYER_VIEWMODEL)
  // The character visibility pass starts at 400 Source units and finishes at 1400.
  float distanceWeight = smoothstep(400.0, 1400.0, length(surfaceToEye));
  #ifdef PLAYER_TRANSLUCENT
    outgoingLight *= mix(1.0, playerDistanceContrast.a, distanceWeight);
  #else
    if (distanceWeight > 0.0) {
      const vec3 luminance = vec3(0.2125, 0.7154, 0.0721);
      float exposure = max(dot(playerDistanceContrast.rgb, luminance), max(playerDistanceContrast.a, 0.001));
      vec3 hue = playerDistanceContrast.rgb / exposure;
      float dark = min(hue.r, min(hue.g, hue.b));
      float bright = max(hue.r, max(hue.g, hue.b));
      hue = mix(hue, vec3(1.0), smoothstep(0.45, 0.55, (bright - dark) / max(bright + dark, 0.001)));
      float ambient = clamp(dot(probe.rgb, luminance), 0.0, 1.0);
      float base = dot(albedo, luminance);
      float gain = (2.0 + (1.0 - smoothstep(0.0, 0.5, abs(ambient * exposure - base))))
        * 0.5 * (smoothstep(0.0, 1.0, base / exposure) + smoothstep(0.0, 0.15, base - exposure));
      vec3 contrasted = min(outgoingLight * hue * gain, vec3(1.0))
        + max(outgoingLight - 1.0, vec3(0.0)) * playerDistanceContrast.a;
      outgoingLight = mix(outgoingLight, contrasted, 0.8 * distanceWeight);
    }
  #endif
#endif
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

export type PlayerStickerFinish = {
  readonly levelsBoost: readonly [number, number, number, number];
  readonly sizeAndFit: readonly [number, number, number, number];
} & (
  | { readonly kind: 'holo' }
  | { readonly kind: 'glitter'; readonly flakeLayer: number; readonly colourSize: readonly [number, number] }
);

export interface PlayerStickerLayers {
  readonly data: Texture;
  readonly colour: Texture;
  readonly projectionSize: readonly [number, number];
  readonly finishes: readonly PlayerStickerFinish[];
}

type PlayerMaterialSource = SkinnedMaterial & { readonly stickerLayers?: PlayerStickerLayers };

export function playerEyeRig(model: SkinnedModel) {
  if (!model.materials.some((material) => material.eyes !== undefined)) return undefined;
  const bones = ['eyeball_l', 'eyeball_r', 'eye_target'].map((name) => model.skeleton.bones.indexOf(name));
  if (bones[0]! < 0 || bones[1]! < 0) return undefined;
  const bind = bones.map((bone) => bone < 0 ? new Matrix4() : new Matrix4().fromArray(model.inverseBinds, bone * 16).invert());
  return { bones, bind };
}

export function createPlayerMaterial(
  source: PlayerMaterialSource, texture: PlayerTextureLookup, lighting: PlayerLightingUniforms, display?: Record<string, IUniform>,
  viewmodel?: ViewmodelLightingUniforms, weapon = false, eyeRig?: ReturnType<typeof playerEyeRig>,
): MeshBasicMaterial {
  const blended = source.alpha === 'blend';
  const material = new MeshBasicMaterial({
    map: source.texture === null ? null : texture(source.texture, true),
    color: new Color(...source.tint),
    opacity: source.opacity === undefined ? 1 : povIronsightOpacity(source.opacity, 0),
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
  const layers = weapon ? source.stickerLayers : undefined;
  const finishes = layers?.finishes ?? [];
  const stickerDeclarations: string[] = [];
  const stickerCalls: string[] = [];
  if (layers !== undefined) {
    material.defines['PLAYER_STICKER_FINISH'] = '';
    surfaceUniforms['playerStickerData'] = { value: layers.data };
    surfaceUniforms['playerStickerColour'] = { value: layers.colour };
    surfaceUniforms['playerStickerProjectionSize'] = { value: layers.projectionSize };
  }
  finishes.forEach((finish, index) => {
    const prefix = `playerSticker${index}`;
    const settings = `${prefix}Settings`, levels = `${prefix}Levels`;
    surfaceUniforms[levels] = { value: finish.levelsBoost };
    surfaceUniforms[settings] = { value: finish.sizeAndFit };
    stickerDeclarations.push(`uniform vec4 ${levels}, ${settings};`);
    if (finish.kind === 'holo') {
      stickerCalls.push(`albedo += stickerHolo(${index}, vPlayerSurfaceUv, view, geometricNormal, sunDirection, ${levels}, ${settings});`);
    } else {
      const size = `${prefix}ColourSize`;
      surfaceUniforms[size] = { value: finish.colourSize };
      stickerDeclarations.push(`uniform vec2 ${size};`);
      stickerCalls.push(`stickerSelfIllumination += stickerGlitter(${index}, ${finish.flakeLayer}, vPlayerSurfaceUv, view, geometricNormal, vActorPosition, ${levels}, ${settings}, ${size});`);
    }
  });
  if (source.sheen !== undefined) {
    material.defines['PLAYER_SHEEN'] = '';
    surfaceUniforms['playerSheen'] = { value: source.sheen };
  }
  if (source.distanceContrast !== undefined) {
    material.defines['PLAYER_DISTANCE_CONTRAST'] = '';
    if (blended) material.defines['PLAYER_TRANSLUCENT'] = '';
    surfaceUniforms['playerDistanceContrast'] = {
      value: [...source.distanceContrast.averageAlbedo, source.distanceContrast.exposure],
    };
  }
  const eyes = source.eyes;
  if (eyes !== undefined && eyeRig !== undefined) {
    material.defines['PLAYER_EYES'] = '';
    const [left, right, target] = eyeRig.bones;
    surfaceUniforms['playerEyeAlbedo'] = { value: texture(eyes.albedo, true) };
    surfaceUniforms['playerEyeMask'] = { value: texture(eyes.mask, false) };
    surfaceUniforms['playerEyeShape'] = { value: [eyes.radius, eyes.irisSize, eyes.pupilSize, eyes.hueShift] };
    surfaceUniforms['playerEyeSaturation'] = { value: eyes.saturation };
    surfaceUniforms['playerEyeBind'] = { value: eyeRig.bind };
    surfaceUniforms['playerEyeBones'] = { value: [left, right, eyes.pointAtTarget ? target : -1] };
    surfaceUniforms['playerWalleye'] = { value: eyes.walleye };
  }
  if (weapon && !source.normalRoughnessInBlue) {
    material.defines['PLAYER_WEAPON'] = '';
    surfaceUniforms['playerMetalnessTransitionBias'] = { value: source.metalnessTransitionBias };
  }
  if (source.normal !== null) {
    material.defines['PLAYER_NORMAL'] = '';
    if (source.normalRoughnessInBlue) material.defines['PLAYER_NORMAL_ROUGHNESS_IN_BLUE'] = '';
    surfaceUniforms['playerNormalMap'] = { value: texture(source.normal, false) };
  }
  if (source.roughnessMetalness !== null) {
    material.defines['PLAYER_ROUGHNESS_METALNESS'] = '';
    surfaceUniforms['playerRoughnessMetalness'] = { value: texture(source.roughnessMetalness, false) };
    surfaceUniforms['playerMetalnessRange'] = { value: source.metalnessRange };
  }
  if (source.occlusion !== null) {
    material.defines['PLAYER_OCCLUSION'] = '';
    material.defines['PLAYER_OCCLUSION_CHANNEL'] = source.occlusionChannel;
    if (source.occlusionChannel === 'b') material.defines['PLAYER_PACKED_SURFACE'] = '';
    else surfaceUniforms['playerOcclusion'] = { value: texture(source.occlusion, false) };
  }
  if (source.anisotropicGloss !== undefined) {
    material.defines['PLAYER_ANISOTROPY'] = '';
    surfaceUniforms['playerAnisotropicGloss'] = { value: texture(source.anisotropicGloss, false) };
    if (source.sphericalAnisotropy !== undefined) {
      material.defines['PLAYER_SPHERICAL_ANISOTROPY'] = '';
      surfaceUniforms['playerSphericalAnisotropy'] = { value: source.sphericalAnisotropy };
    }
  }
  const skin = source.skinScattering;
  if (skin !== undefined) {
    material.defines['PLAYER_SKIN'] = '';
    surfaceUniforms['playerSssMask'] = { value: texture(skin.mask, false) };
    surfaceUniforms['playerDiffuseFalloff'] = { value: texture(skin.diffuseFalloff, true) };
    surfaceUniforms['playerCurvatureScale'] = { value: skin.curvatureScale };
    surfaceUniforms['playerNormalSoftness'] = { value: skin.normalSoftness };
  }
  material.onBeforeCompile = (shader) => {
    const { atmosphere, bakedLocalLights: _bakedLocalLights, ...shared } = lighting;
    Object.assign(shader.uniforms, shared, atmosphere, display, surfaceUniforms, viewmodel);
    shader.vertexShader = VERTEX_PARS + shader.vertexShader.replace('#include <worldpos_vertex>', VERTEX_NORMAL);
    shader.fragmentShader = FRAGMENT_PARS + stickerDeclarations.join('\n') + '\n' + shader.fragmentShader
      .replace('#include <map_fragment>', FRAGMENT_ALBEDO)
      .replace('#include <opaque_fragment>', source.unlit === true
        ? 'outgoingLight = mapTonemap(outgoingLight);\n#include <opaque_fragment>'
        : FRAGMENT_OUTPUT.replace('/* sticker finishes */', stickerCalls.join('\n')));
  };
  // One source; Three keys the variants by defines, skinning and map.
  const finishKey = finishes.map(({ kind }) => kind).join('/');
  material.customProgramCacheKey = () => source.unlit === true ? 'player-unlit' : `player-actor:${finishKey}`;
  return material;
}
