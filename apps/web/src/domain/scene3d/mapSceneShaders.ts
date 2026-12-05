import { MAP_GLASS_GLSL } from './mapGlassShader';
import { MAP_WATER_GLSL } from './mapWaterShader';
import { SMOKE_SUN_SHADOWS } from './smokeSunShadows';
import { PLAYER_SUN_SHADOW_GLSL } from './playerSunShadows';
import { MAP_BAKED_LOCAL_LIGHTS_GLSL } from './mapLocalLights';
import { DYNAMIC_POINT_LIGHT_GLSL } from './combatEffects';
import { DIRECTIONAL_ACTOR_PROBES, MAP_ACTOR_PROBES } from './mapActorProbes';
import { MAP_FOG_GLSL as ATMOSPHERE_FOG_GLSL } from './mapAtmosphereShader';
import { FOLIAGE_WIND } from './mapFoliageWindShader';
import { SKY_BACKDROP_GLSL } from './skyEffects';
import { FOLIAGE_TRANSMISSION_GLSL } from './mapFoliageShading';
import { MAP_PUDDLE_DIFFUSE_GLSL } from './mapWetness';

/**
 * GLSL of the map scene. One source for every surface, selected by defines (which
 * Three makes part of the program key), patched into MeshBasicMaterial so that
 * clipping, alpha testing and blending stay Three's.
 *
 * Layer blends, water and surface lighting follow ValveResourceFormat's shaders
 * (MIT, see public/licenses).
 */

/** `c` is linear light; every surface and the sky cube end here, except modulation. */
export const TONEMAP = `
uniform bool mapOutputLinear;
uniform vec4 toneCurve;
uniform vec4 toneRange;
vec3 mapTonemap(vec3 c) {
  if (mapOutputLinear) return c;
  vec3 x = min(c * toneRange.y, vec3(toneRange.z));
  vec3 value = x * (toneCurve.x * x + toneCurve.y) / max(x * (toneCurve.z * x + toneCurve.w) + toneRange.x, vec3(1e-6));
  // The output encoding takes a power of the value.
  return max(value * toneRange.w, vec3(0.0));
}
`;

const SKY_CUBE = `
#ifndef VMSC_SKY_GLSL
#define VMSC_SKY_GLSL
uniform samplerCube skyCube;
uniform vec3 skyIntensity;
uniform vec2 skyYaw;
uniform float mapSkyMaxLod;
uniform bool mapHasSky;
vec3 mapToSource(vec3 world) { return vec3(world.x, -world.z, world.y); }
vec3 mapSkyDirection(vec3 direction) {
  vec3 v = mapToSource(direction);
  return vec3(skyYaw.x * v.x + skyYaw.y * v.y, -skyYaw.y * v.x + skyYaw.x * v.y, v.z);
}
vec3 sampleMapSky(vec3 direction, float lod) {
  if (!mapHasSky) return vec3(0.0);
  return textureLod(skyCube, mapSkyDirection(direction), clamp(lod, 0.0, mapSkyMaxLod)).rgb * skyIntensity;
}
#endif
`;

/** Linear HDR sample in Three world space. Pair with mapLocalIblUniforms. */
export const MAP_LOCAL_IBL_GLSL = `
${SKY_CUBE}
#ifndef VMSC_LOCAL_IBL_GLSL
#define VMSC_LOCAL_IBL_GLSL
uniform bool mapHasLocalIbl;
uniform highp sampler2D mapIblAtlas;
uniform highp sampler2D mapIblLookup;
uniform vec3 mapIblGrid;
uniform vec3 mapIblOrigin;
uniform float mapIblCell;
uniform int mapIblFirstProbe;
uniform float mapIblColumns;
vec4 mapIblEntry(int index) {
  return texelFetch(mapIblLookup, ivec2(index & 1023, index >> 10), 0);
}
vec2 mapOctahedron(vec3 direction) {
  vec3 p = direction / max(dot(abs(direction), vec3(1.0)), 1e-5);
  vec2 oct = p.z < 0.0 ? (1.0 - abs(p.yx)) * mix(vec2(-1.0), vec2(1.0), greaterThanEqual(p.xy, vec2(0.0))) : p.xy;
  return oct * 0.375 + 0.5;
}
vec3 mapIblTile(float slice, vec3 direction, float roughness) {
  vec2 tile = vec2(mod(slice, mapIblColumns), floor(slice / mapIblColumns));
  #ifdef MAP_LOCAL_REFLECTION
    roughness = sqrt(roughness);
  #endif
  return textureLod(mapIblAtlas, (tile + mapOctahedron(direction)) / mapIblColumns, roughness * 3.0).rgb;
}
float mapIblLane(vec4 entry, int lane) {
  return lane < 2 ? (lane == 0 ? entry.x : entry.y) : (lane == 2 ? entry.z : entry.w);
}
vec3 sampleLocalReflection(vec3 worldPos, vec3 worldReflectDir, float roughness, out vec4 normalization) {
  roughness = clamp(roughness, 0.0, 1.0);
  vec3 result = vec3(0.0);
  normalization = vec4(0.0);
  float remaining = 1.0;
  if (mapHasLocalIbl) {
    vec3 p = mapToSource(worldPos);
    vec3 dir = mapToSource(worldReflectDir);
    vec3 cell = floor((p - mapIblOrigin) / mapIblCell);
    if (all(greaterThanEqual(cell, vec3(0.0))) && all(lessThan(cell, mapIblGrid))) {
      vec4 header = mapIblEntry(int(cell.x + mapIblGrid.x * (cell.y + mapIblGrid.y * cell.z)));
      vec4 overflow = vec4(0.0);
      int samples = 0;
      for (int i = 0; i < int(header.x); i++) {
        int probe;
        if (i < 2) probe = int(i == 0 ? header.z : header.w);
        else {
          int lane = (i - 2) & 3;
          if (lane == 0) overflow = mapIblEntry(int(header.y) + ((i - 2) >> 2));
          probe = int(mapIblLane(overflow, lane));
        }
        int at = mapIblFirstProbe + probe * 8;
        vec4 low = mapIblEntry(at + 3), high = mapIblEntry(at + 4);
        bool axisAligned = low.w < 0.0;
        mat3 worldToBox = mat3(1.0);
        vec3 q = p;
        if (!axisAligned) {
          vec4 x = mapIblEntry(at), y = mapIblEntry(at + 1), z = mapIblEntry(at + 2);
          worldToBox = transpose(mat3(x.xyz, y.xyz, z.xyz));
          q = worldToBox * p + vec3(x.w, y.w, z.w);
        }
        vec3 inside = min(q - low.xyz, high.xyz - q);
        if (min(inside.x, min(inside.y, inside.z)) < 0.0) continue;
        vec4 capture = axisAligned ? mapIblEntry(at) : vec4(0.0);
        bool separateProjection = capture.w == 0.0;
        vec4 boxMin = separateProjection ? mapIblEntry(at + 5) : low;
        vec4 boxMax = separateProjection ? mapIblEntry(at + 6) : high;
        vec3 invFade = axisAligned ? mapIblEntry(at + 1).xyz : vec3(high.w, boxMin.w, boxMax.w);
        vec3 edge = clamp(inside * invFade, 0.0, 1.0);
        float weight = min(edge.x, min(edge.y, edge.z));
        if (weight <= 0.0) continue;
        #ifdef MAP_WETNESS
          weight *= weight * (3.0 - 2.0 * weight);
        #endif
        vec3 corrected = dir;
        #ifdef MAP_LOCAL_REFLECTION
        if (roughness < 1.0) {
        #else
        if (roughness < 0.8) {
        #endif
          vec3 ray = axisAligned ? dir : worldToBox * dir;
          vec3 inv = mix(vec3(-1.0), vec3(1.0), greaterThanEqual(ray, vec3(0.0))) / max(abs(ray), 1e-5);
          vec3 a = (boxMin.xyz - q) * inv, b = (boxMax.xyz - q) * inv;
          vec3 enter = min(a, b), exit = max(a, b);
          float distance = min(exit.x, min(exit.y, exit.z));
          if (distance >= max(0.0, max(enter.x, max(enter.y, enter.z)))) {
            vec3 hit = q + ray * distance - capture.xyz;
            if (dot(hit, hit) > 1e-5) {
              corrected = axisAligned ? hit : transpose(worldToBox) * hit;
              #ifdef MAP_LOCAL_REFLECTION
                corrected = mix(normalize(corrected), dir, roughness);
              #else
                if (roughness > 0.65) corrected = mix(normalize(corrected), dir, smoothstep(0.65, 0.8, roughness));
              #endif
            }
          }
        }
        float slice = axisAligned ? -low.w - 1.0 : low.w;
        result += remaining * weight * mapIblTile(slice, corrected, roughness);
        normalization += remaining * weight * mapIblEntry(at + 7);
        remaining *= 1.0 - weight;
        #ifdef MAP_WETNESS
          if (remaining < 0.01) break;
        #else
          if (++samples == 2 || remaining < 0.01) break;
        #endif
      }
    }
  }
  #ifdef MAP_WETNESS
    float coverage = 1.0 - remaining;
    if (coverage > 0.0) {
      normalization /= coverage;
      return result / coverage;
    }
  #endif
  if (remaining > 0.0) result += remaining * sampleMapSky(worldReflectDir, roughness * mapSkyMaxLod);
  return result;
}

vec3 sampleLocalReflection(vec3 worldPos, vec3 worldReflectDir, float roughness) {
  vec4 normalization;
  return sampleLocalReflection(worldPos, worldReflectDir, roughness, normalization);
}

vec3 sampleSurfaceReflection(vec3 position, vec3 ray, vec3 normal, float roughness, float metalness, vec3 irradiance) {
  vec3 result = irradiance;
  #ifdef MAP_LIGHT_LIGHTMAP
    // Rough dielectrics reflect the irradiance at the surface. A sharper
    // reflection keeps the probe's directional detail and takes its visibility
    // from the ratio of the lightmap to the probe's diffuse lobe.
    #ifdef MAP_WETNESS
      float lightmapAmount = 0.0;
    #else
      float lightmapAmount = mapHasLocalIbl ? clamp((roughness - 0.2) * 10.0, 0.0, 1.0) * (1.0 - metalness) : 0.0;
    #endif
    if (lightmapAmount < 1.0) {
      vec4 normalization;
      result = sampleLocalReflection(position, ray, roughness, normalization);
      const vec3 luma = vec3(0.2125, 0.7154, 0.0721);
      if (mapHasLocalIbl) {
        float probeLuminance = normalization.w > 0.0 ? dot(vec4(mapToSource(normal), 1.0), normalization)
          : dot(sampleLocalReflection(position, normal, 1.0), luma);
        #ifdef MAP_WETNESS
          // DXBC uses an affine cap in roughness. The runtime coefficients
          // are unavailable, so preserve unit gain at the mirror endpoint.
          float cap = 1.0 + roughness;
        #else
          float cap = 1.0;
        #endif
        float visibility = probeLuminance > 1e-4 ? min(cap, dot(irradiance, luma) / probeLuminance) : 1.0;
        result = mix(result * visibility, irradiance, lightmapAmount);
      }
    }
  #else
    result = sampleLocalReflection(position, ray, roughness);
  #endif
  return result;
}

vec3 mapEnvironmentFresnel(vec3 f0, float noV, float roughness) {
  float grazing = 1.0 - clamp(noV, 0.0, 1.0);
  float square = grazing * grazing;
  return f0 + (max(vec3(1.0 - roughness), f0) - f0) * square * square * grazing;
}
vec3 mapSpecularDirection(vec3 n, vec3 view, float roughness) {
  float alpha = roughness * roughness;
  float smoothness = 1.0 - alpha;
  return normalize(mix(n, reflect(-view, n), smoothness * (sqrt(smoothness) + alpha)));
}
#endif
`;

export const ENVIRONMENT_BRDF = `
#ifdef MAP_ENVIRONMENT_BRDF_PACKED
  uniform int mapIblBrdfStart;
  vec2 mapBrdfTexel(ivec2 p) {
    return mapIblEntry(mapIblBrdfStart + p.y * 64 + p.x).rg;
  }
  vec2 mapReadBrdf(vec2 p) {
    p *= 63.0;
    ivec2 a = ivec2(p);
    ivec2 b = min(a + 1, ivec2(63));
    vec2 f = fract(p);
    return mix(mix(mapBrdfTexel(a), mapBrdfTexel(ivec2(b.x, a.y)), f.x),
      mix(mapBrdfTexel(ivec2(a.x, b.y)), mapBrdfTexel(b), f.x), f.y);
  }
#else
  uniform sampler2D mapBrdf;
  vec2 mapReadBrdf(vec2 p) {
    return textureLod(mapBrdf, p * (63.0 / 64.0) + (0.5 / 64.0), 0.0).rg;
  }
#endif
vec3 mapEnvironmentBrdf(vec3 f0, float noV, float roughness, out vec3 multi) {
  vec2 brdf = mapReadBrdf(vec2(roughness, sqrt(1.0 - clamp(noV, 0.0, 1.0))));
  vec3 single = mix(vec3(brdf.x), vec3(brdf.y), f0);
  float missing = 1.0 - brdf.y;
  vec3 average = f0 + (1.0 - f0) / 21.0;
  multi = single * average * missing / max(vec3(1.0) - average * missing, vec3(1e-5));
  return single;
}
`;

export const MAP_FOG_GLSL = `${SKY_CUBE}${ATMOSPHERE_FOG_GLSL}`;

/* ── vertex ───────────────────────────────────────────────────────────── */

export const VERTEX_PARS = `
attribute vec4 tint;
uniform vec4 uvTransform;
uniform float depthLift;
#ifdef MAP_WATER_OPAQUE_SCENE
  uniform vec2 waterOptics;
#endif
varying vec4 vTint;
varying vec3 vMapView;
#ifdef MAP_VERTEX_NORMAL
  attribute vec2 mapVertexNormal;
  varying vec3 vMapVertexNormal;
#endif
#ifdef MAP_LIGHT_LIGHTMAP
  attribute vec2 mapLightmapUv;
  uniform vec2 lightmapScale;
  // An edge sample outside its triangle would read the neighbouring chart.
  centroid varying vec2 vLightmapUv;
#endif
#ifdef MAP_LIGHT_VERTEX
  attribute vec4 mapLight;
  varying vec4 vMapLight;
#endif
#ifdef MAP_PAINT
  attribute vec4 mapPaint;
  varying vec4 vPaint;
#endif
#ifdef MAP_SECOND_UV
  attribute vec2 mapUv2;
  uniform vec4 uv2Transform;
#endif
#ifdef MAP_SURFACE_LAYERS
  varying vec4 vSurfaceUv;
  uniform vec4 surfaceUvGrid;
#endif
#ifdef MAP_LAYER_UVS
  // Affine rows of layers 1 to 3 and the overlay, or of the two layers and their mask.
  uniform vec3 layerRowU[4];
  uniform vec3 layerRowV[4];
  uniform float layerSet[4];
  varying vec4 vLayerUv01;
  varying vec4 vLayerUv23;
#endif
#ifdef MAP_TWO_TEXTURE
  uniform vec2 mapPrimaryUvRate;
  uniform float mapMaterialTime;
#endif
#ifdef MAP_BLEND_HEIGHT
  attribute vec4 mapColor;
  uniform vec3 colorTint;
  varying vec3 vVertexPaint;
#endif
#if defined(MAP_BLEND_HEIGHT) || defined(MAP_SURFACE_PROJECTED) || defined(MAP_WETNESS)
  uniform vec3 gridOrigin;
  uniform vec3 gridStep;
  varying vec3 vSourcePosition;
#endif
#ifdef MAP_DECAL
  varying vec2 vDecalUv;
#endif
#ifdef MAP_SELF_ILLUM_UV2
  varying vec2 vSelfIllumUv;
#endif
${FOLIAGE_WIND}
`;

// Quantised UVs and the material's UV transform are folded into one uniform;
// the tint is stored sRGB encoded and interpolated linearly.
export const VERTEX_UV = `
vMapUv = MAP_UV * uvTransform.xy + uvTransform.zw;
vTint = vec4(mix(
  pow(tint.rgb * 0.9478672986 + 0.0521327014, vec3(2.4)),
  tint.rgb * 0.0773993808,
  vec3(lessThanEqual(tint.rgb, vec3(0.04045)))
), tint.a);
#ifdef MAP_LIGHT_LIGHTMAP
  vLightmapUv = mapLightmapUv * lightmapScale;
#endif
#ifdef MAP_LIGHT_VERTEX
  vMapLight = vec4(mapLight.rgb * mapLight.rgb * 4.0, mapLight.a);
#endif
#ifdef MAP_PAINT
  vPaint = mapPaint;
#endif
#ifdef MAP_SECOND_UV
  vec2 secondUv = mapUv2 * uv2Transform.xy + uv2Transform.zw;
#endif
#ifdef MAP_SELF_ILLUM_UV2
  vSelfIllumUv = secondUv;
#endif
#ifdef MAP_SURFACE_LAYERS
  #ifdef MAP_LAYER_UVS
    // Layer transforms apply on top of the scrolling primary UV.
    vSurfaceUv.xy = vMapUv;
  #else
    vSurfaceUv.xy = MAP_UV * surfaceUvGrid.xy + surfaceUvGrid.zw;
  #endif
  #ifdef MAP_SECOND_UV
    vSurfaceUv.zw = secondUv;
  #else
    vSurfaceUv.zw = vec2(0.0);
  #endif
#endif
#ifdef MAP_DECAL
  vDecalUv = secondUv;
#endif
#ifdef MAP_LAYER_UVS
  vec2 layerUv[4];
  for (int i = 0; i < 4; i++) {
    #ifdef MAP_SECOND_UV
      vec3 source = vec3(layerSet[i] > 1.5 ? secondUv : vMapUv, 1.0);
    #else
      vec3 source = vec3(vMapUv, 1.0);
    #endif
    layerUv[i] = vec2(dot(layerRowU[i], source), dot(layerRowV[i], source));
  }
  vLayerUv01 = vec4(layerUv[0], layerUv[1]);
  #ifdef MAP_TWO_TEXTURE
    vLayerUv01.xy += fract(mapPrimaryUvRate * mapMaterialTime);
  #endif
  vLayerUv23 = vec4(layerUv[2], layerUv[3]);
#endif
#ifdef MAP_BLEND_HEIGHT
  // The painted colour is stored as it is used, not sRGB encoded.
  vVertexPaint = colorTint * mix(vec3(1.0), mapColor.rgb, mapColor.a);
#endif
#if defined(MAP_BLEND_HEIGHT) || defined(MAP_SURFACE_PROJECTED) || defined(MAP_WETNESS)
  vSourcePosition = position * gridStep + gridOrigin;
#endif
`;

// The lift is along the view ray, so the vertex covers the same pixels at a
// nearer depth.
export const VERTEX_PROJECT = `
#include <project_vertex>
#ifdef MAP_VERTEX_NORMAL
  vec2 oct = (mapVertexNormal - 127.0) / 127.0;
  float normalZ = 1.0 - abs(oct.x) - abs(oct.y);
  oct -= max(-normalZ, 0.0) * sign(oct);
  // The stored normal is in Source units, so remove the position grid's scale.
  mat3 placement = mat3(normalize(modelMatrix[0].xyz), normalize(modelMatrix[1].xyz), normalize(modelMatrix[2].xyz));
  vMapVertexNormal = mapVertexNormal.x == 255.0 ? vec3(0.0) : placement * normalize(vec3(oct, normalZ));
#endif
#if defined(MAP_WATER_OPAQUE_SCENE) && !defined(MAP_WATER_FLOW)
  // The extractor has applied the vertical lift. Apply the view-dependent
  // horizontal part of the fancy-water vertex displacement here.
  vec3 waterWorld = (modelMatrix * vec4(transformed, 1.0)).xyz;
  vec3 waterView = cameraPosition - waterWorld;
  waterView.y += waterOptics.x;
  vec2 parallax = waterView.xz * (0.7 / max(abs(waterView.y), 1e-4)) * sign(waterView.y);
  parallax *= waterOptics.x * min(1.0, 20.0 / max(length(parallax), 1e-4));
  mvPosition.xyz += mat3(viewMatrix) * vec3(parallax.x, 0.0, parallax.y);
#endif
#ifdef MAP_FOLIAGE_VERTEX_LIGHTING
  vFoliageHeightAlpha = mapColor.xw;
#endif
#ifdef MAP_FOLIAGE_WIND
  vec3 world = (modelMatrix * vec4(transformed, 1.0)).xyz;
  vec3 source = vec3(world.x, -world.z, world.y);
  vec3 wind = foliageOffset(source, clamp(mapColor, vec4(0.001), vec4(1.0)));
  mvPosition.xyz += mat3(viewMatrix) * vec3(wind.x, wind.z, -wind.y);
#endif
#ifdef MAP_WORLD_VIEW
  vMapView = -mvPosition.xyz * mat3(viewMatrix);
#else
  vMapView = -mvPosition.xyz;
#endif
gl_Position = projectionMatrix * vec4(mvPosition.xyz * (1.0 - depthLift / length(mvPosition.xyz)), 1.0);
`;

/* ── fragment ─────────────────────────────────────────────────────────── */

const LIGHT = `
uniform vec3 sunDirection;
uniform vec3 sunColor;
#ifdef MAP_LIGHT_LIGHTMAP
  uniform sampler2D irradianceMap;
  uniform sampler2D shadowMap;
  uniform vec4 shadowMask;
  centroid varying vec2 vLightmapUv;
#endif
#ifdef MAP_LIGHT_VERTEX
  varying vec4 vMapLight;
#endif
/* The geometric face normal in world space, towards the viewer. */
vec3 mapFaceNormal() {
  vec3 normal = normalize(cross(dFdx(vMapView), dFdy(vMapView)));
  #ifdef MAP_WORLD_VIEW
    return normal;
  #else
    return normal * mat3(viewMatrix);
  #endif
}
#ifdef MAP_VERTEX_NORMAL
  varying vec3 vMapVertexNormal;
#endif
vec3 mapNormal() {
  #ifdef MAP_VERTEX_NORMAL
    if (dot(vMapVertexNormal, vMapVertexNormal) > 1e-6) {
      #ifdef MAP_KEEP_BACKFACE_NORMAL
        return normalize(vMapVertexNormal);
      #else
        return normalize(vMapVertexNormal) * (gl_FrontFacing ? 1.0 : -1.0);
      #endif
    }
  #endif
  #ifdef MAP_KEEP_BACKFACE_NORMAL
    return mapFaceNormal() * (gl_FrontFacing ? 1.0 : -1.0);
  #else
    return mapFaceNormal();
  #endif
}
vec3 mapWorldPosition() {
  #ifdef MAP_WORLD_VIEW
    return cameraPosition - vMapView;
  #else
    return cameraPosition - vMapView * mat3(viewMatrix);
  #endif
}
vec3 mapViewDirection() {
  #ifdef MAP_WORLD_VIEW
    return normalize(vMapView);
  #else
    return normalize(vMapView) * mat3(viewMatrix);
  #endif
}
/* Irradiance in rgb and the visible share of the sun. */
vec4 mapLighting(float directional) {
  #ifdef MAP_LIGHT_LIGHTMAP
    vec4 baked = vec4(texture2D(irradianceMap, vLightmapUv).rgb, 1.0 - dot(texture2D(shadowMap, vLightmapUv), shadowMask));
    // The baker leaves what no player sees unlit. Where the lightmap is 2^-10 of the probe irradiance or darker,
    // the probes' irradiance lights the surface; from 2^-8 on the lightmap stays as it is. The share of the sun
    // stays the lightmap's: the probes are too coarse to place a shadow. The extractor lights the 3D skybox's
    // vertices by the same rule.
    float probes = max(max(vMapLight.r, vMapLight.g), vMapLight.b);
    float unbaked = probes > 0.0
      ? 1.0 - smoothstep(1.0 / 1024.0, 1.0 / 256.0, max(max(baked.r, baked.g), baked.b) / probes)
      : 0.0;
    return vec4(mix(baked.rgb * directional, vMapLight.rgb, unbaked), baked.a);
  #elif defined(MAP_LIGHT_VERTEX)
    return vMapLight;
  #else
    return vec4(1.0, 1.0, 1.0, 0.0);
  #endif
}
vec4 mapLighting() { return mapLighting(1.0); }
`;

const HEIGHT_BLEND = `
#if MAP_LAYERS > 1
#ifdef MAP_LAYER_COLOR_ALIAS_2
  #define layerColor2 MAP_LAYER_COLOR_ALIAS_2
#else
  uniform sampler2D layerColor2;
#endif
#endif
#ifndef MAP_HEIGHT_SLICE_1
  uniform sampler2D layerHeight1;
#endif
#if MAP_LAYERS > 1 && !defined(MAP_HEIGHT_SLICE_2)
  #ifdef MAP_LAYER_HEIGHT_ALIAS_2
    #define layerHeight2 MAP_LAYER_HEIGHT_ALIAS_2
  #else
    uniform sampler2D layerHeight2;
  #endif
#endif
#if MAP_LAYERS == 3
  #ifdef MAP_LAYER_COLOR_ALIAS_3
    #define layerColor3 MAP_LAYER_COLOR_ALIAS_3
  #else
    uniform sampler2D layerColor3;
  #endif
  #ifndef MAP_HEIGHT_SLICE_3
    #ifdef MAP_LAYER_HEIGHT_ALIAS_3
      #define layerHeight3 MAP_LAYER_HEIGHT_ALIAS_3
    #else
      uniform sampler2D layerHeight3;
    #endif
  #endif
#endif
#ifdef MAP_HEIGHT_ARRAY
  uniform highp sampler2DArray layerHeightArray;
#endif
#ifdef MAP_OVERLAY
  uniform sampler2D overlayMap;
  uniform vec3 overlayLayerStrength;
  uniform vec3 overlayMaskStrength;
  uniform vec2 overlayContrast;
#endif
uniform vec3 layerRowU[4];
uniform vec3 layerRowV[4];
uniform float layerSet[4];
uniform vec4 heightBand[3];   // scale, zero point, softness, mask with height
uniform vec2 heightResolution[MAP_LAYERS];
uniform float blendDistanceSoftness;
uniform vec4 layerMix[3];     // underlying influence, colour overlay, colour replace, model tint
uniform vec4 layerMask[3];    // tint mask contrast and brightness, vertex colour mode
uniform vec4 correctRows[9];
uniform vec4 tintedRows[9];
uniform vec4 facing[2];       // direction of layers 2 and 3, and whether it applies
uniform vec2 facingRange[2];  // spread and softness
uniform float modelTintAmount;
varying vec3 vVertexPaint;

const vec3 LUMA = vec3(0.2125, 0.7154, 0.0721);

#ifdef MAP_LAYER_SURFACE
uniform vec4 layerComposition[2];
vec2 layerNormalReplaceMask = vec2(1.0);
vec3 mapFacingLayerNormal0(vec3 face);
#if MAP_LAYERS == 3
vec3 mapFacingLayerNormal1(vec3 face);
#endif

#ifdef MAP_LAYER_BEVEL
uniform vec4 bevelShape[2];
uniform vec3 bevelCurveAndAmount[2];
vec3 layerBevelNormal[2];
float layerBevelWeight[2] = float[](0.0, 0.0);

float bevelPaint(float paint, float scale) {
  return clamp(paint * scale, 0.0, 1.0) * clamp((1.0 - paint) * scale, 0.0, 1.0);
}

void mapBevel(int index, vec3 normal, float lift, float amount) {
  // DXBC differentiates the displaced Source position and combines the
  // resulting normal with the lower layer before replacing its normal.
  vec3 p = mapWorldPosition() + normal * lift;
  vec3 bevel = cross(dFdx(p), dFdy(p));
  float area = dot(bevel, bevel);
  layerBevelNormal[index] = area > 0.0 ? normalize(bevel) : normal;
  layerBevelWeight[index] = amount;
}

#ifdef MAP_NEW_BLENDING
void mapNewBevel(int index, vec3 normal, float paint, float difference, float heightScale, float softness, float weight) {
  vec4 shape = bevelShape[index];
  if (shape.w == 0.0 || shape.x == 0.0) return;
  vec3 curve = bevelCurveAndAmount[index];
  float transition = bevelPaint(paint, 5.0);
  if (transition == 0.0) return;
  float spread = transition * shape.x * (0.5 + 0.5 * heightScale);
  float width = transition * (softness + shape.y);
  float position = difference + shape.z;
  float boundary = 1.0 - smoothstep(spread - width, spread + width, abs(position));
  float amount = boundary * (1.0 - clamp(width / shape.x * 0.01, 0.0, 1.0)) * mix(curve.y, curve.z, weight);
  float profile = clamp(0.5 + 0.5 * position / (spread + width), 0.0, 1.0);
  float power = 1.0 + 10.0 * curve.x * curve.x;
  float lift = curve.x > 0.0 ? pow(profile, power) : 1.0 - pow(1.0 - profile, power);
  mapBevel(index, normal, lift, amount * shape.w);
}
#else
void mapOldBevel(int index, vec3 normal, float paint, vec3 below, vec3 above, float softness, float weight) {
  vec4 shape = bevelShape[index];
  if (shape.w == 0.0) return;
  vec3 curve = bevelCurveAndAmount[index];
  float lower = below.x * (below.y + shape.y) + below.z;
  float upper = above.x * (above.y - shape.y) + above.z + shape.x;
  vec2 overlap = max(vec2(lower, upper) - max(lower, upper) + softness + shape.y, 0.0);
  float position = overlap.y / (overlap.x + overlap.y + 0.001);
  float power = max(0.2, 2.0 * curve.x);
  float rising = pow(smoothstep(0.0, 0.5, position), power);
  float falling = pow(1.0 - smoothstep(0.5, 1.0, position), power);
  float lift = (1.0 + rising - falling) * shape.w;
  float amount = smoothstep(0.0, max(1e-6, shape.y), paint) * rising * falling * bevelPaint(paint, 10.0)
    * mix(1.0, curve.y, weight) * mix(curve.z, 1.0, weight);
  mapBevel(index, normal, lift, amount);
}
#endif
#endif

vec3 composeLayerNormal(vec3 face, vec3 lower, vec3 upper, vec2 factors, float replaceMask) {
  lower = mix(lower, normalize(lower + upper - face), factors.x);
  return mix(lower, upper, factors.y * replaceMask);
}

void combineLayerSurface(int index, vec3 normal, vec3 upperNormal, float upperRoughness,
    inout vec3 lowerNormal, inout float lowerRoughness) {
  float weight = index == 0 ? environmentAoWeights.x : environmentAoWeights.y;
  #ifdef MAP_LAYER_BEVEL
    if (layerBevelWeight[index] != 0.0) {
      lowerNormal = normalize(lowerNormal + normalize(mix(normal, layerBevelNormal[index], layerBevelWeight[index])) - normal);
    }
  #endif
  #ifdef MAP_BORDER_ROUGHNESS
    vec2 border = index == 0 ? borderAmount2 : borderAmount3;
    lowerRoughness = mix(lowerRoughness, borderShape[index].x, border.x);
    upperRoughness = mix(upperRoughness, borderShape[index].x, border.y);
  #endif
  if (weight <= 0.05) return;
  vec4 mixFactors = layerComposition[index] * weight;
  float replaceMask = index == 0 ? layerNormalReplaceMask.x : layerNormalReplaceMask.y;
  lowerNormal = composeLayerNormal(normal, lowerNormal, upperNormal, mixFactors.xy, replaceMask);
  lowerRoughness *= 1.0 + 2.0 * mixFactors.z * (upperRoughness - lowerRoughness);
  lowerRoughness = mix(lowerRoughness, upperRoughness, mixFactors.w);
}
#endif

#ifdef MAP_BORDER_COLOR
uniform vec4 borderColor[2];
uniform vec2 borderRoughnessEnabled;

vec3 tintBorder(vec3 color, vec4 tint, float amount, float mask) {
  if (tint.w < 0.0 || amount <= 0.0) return color;
  if (tint.w == 3.0) {
    vec3 hue = normalize(max(tint.rgb, vec3(0.001)));
    float luma = dot(color, LUMA);
    float level = min(luma / dot(hue, LUMA), 3.0 * luma * max(tint.r, max(tint.g, tint.b)));
    return mix(color, clamp(mix(color, hue * level, mask), 0.0, 1.0), amount);
  }
  float strength = amount * mask;
  if (tint.w == 1.0) return mix(color, tint.rgb, strength);
  return color * mix(vec3(1.0), tint.rgb * (tint.w == 2.0 ? 2.0 : 1.0), strength);
}
#endif

mat3x2 projectedLayerUv(int layer, vec3 normal, vec3 dx, vec3 dy) {
    vec3 toPlane = vec3(-1.0, 1.0, -1.0) / 64.0;
    vec3 position = vSourcePosition * toPlane;
    vec3 across = dx * toPlane;
    vec3 down = dy * toPlane;
    vec3 facingAxis = abs(normal);
    vec2 uv = position.xy;
    vec2 uvDx = across.xy;
    vec2 uvDy = down.xy;
    if (facingAxis.x > facingAxis.y && facingAxis.x > facingAxis.z) { uv = position.yz; uvDx = across.yz; uvDy = down.yz; }
    else if (facingAxis.y > facingAxis.z) { uv = position.xz; uvDx = across.xz; uvDy = down.xz; }
    vec3 rowU = layerRowU[layer];
    vec3 rowV = layerRowV[layer];
    return mat3x2(vec2(dot(rowU, vec3(uv, 1.0)), dot(rowV, vec3(uv, 1.0))),
      vec2(dot(rowU.xy, uvDx), dot(rowV.xy, uvDx)), vec2(dot(rowU.xy, uvDy), dot(rowV.xy, uvDy)));
}

/* A mesh coordinate set, or for set 0 a projection along the axis the face looks at. */
vec4 sampleLayer(sampler2D map, int layer, vec2 meshUv, vec3 normal, vec3 dx, vec3 dy) {
  vec4 texel;
  if (layerSet[layer] > 0.5) {
    texel = texture2D(map, meshUv);
  } else {
    mat3x2 projection = projectedLayerUv(layer, normal, dx, dy);
    texel = textureGrad(map, projection[0], projection[1], projection[2]);
  }
  return texel;
}

#ifdef MAP_HEIGHT_ARRAY
vec4 sampleHeightArray(float slice, int layer, vec2 meshUv, vec3 normal, vec3 dx, vec3 dy) {
  vec4 texel;
  if (layerSet[layer] > 0.5) {
    texel = texture(layerHeightArray, vec3(meshUv, slice));
  } else {
    mat3x2 projection = projectedLayerUv(layer, normal, dx, dy);
    texel = textureGrad(layerHeightArray, vec3(projection[0], slice), projection[1], projection[2]);
  }
  return texel;
}
#endif

/* Colour correction, the texture tint inside the tint mask, then the instance tint. */
vec3 layerAlbedo(vec3 color, float tintMask, int layer) {
  vec4 c = vec4(color, 1.0);
  int row = layer * 3;
  vec3 corrected = vec3(dot(correctRows[row], c), dot(correctRows[row + 1], c), dot(correctRows[row + 2], c));
  vec3 tinted = vec3(dot(tintedRows[row], c), dot(tintedRows[row + 1], c), dot(tintedRows[row + 2], c));
  vec3 albedo = mix(corrected, tinted, tintMask);
  vec3 instance = vTint.rgb;
  float amount = modelTintAmount * (1.0 - min(min(instance.r, instance.g), instance.b)) * tintMask * layerMix[layer].w;
  vec3 hue = normalize(max(instance, vec3(0.001)));
  float luma = dot(albedo, LUMA);
  float level = min(luma / dot(hue, LUMA), 3.0 * luma * max(max(instance.r, instance.g), instance.b));
  return clamp(mix(albedo, hue * level, amount), 0.0, 1.0);
}

float tintMaskOf(float height, int layer) {
  return clamp(((height - 0.5) * layerMask[layer].x + 0.5) * layerMask[layer].y, 0.0, 1.0);
}

float blendHeightSoftness(float height, vec2 coordinate, int layer) {
  // WebGL 2 has no textureQueryLod. Derive the level from the texel footprint.
  vec2 x = dFdx(coordinate) * heightResolution[layer];
  vec2 y = dFdy(coordinate) * heightResolution[layer];
  float lod = 0.5 * log2(max(1.0, max(dot(x, x), dot(y, y))));
  return lod * lod * (0.0125 + fwidth(height)) * 0.02 * blendDistanceSoftness;
}

float facingMask(int index, vec3 normal) {
  if (facing[index].w < 0.5) return 1.0;
  float towards = dot(facing[index].xyz, normal);
  return clamp(((towards - 1.0) + facingRange[index].x * 2.0) / (max(facingRange[index].y, 1e-4) * 2.0) + 0.5, 0.0, 1.0);
}

#if MAP_LAYERS == 3
float thirdLayerFacing(vec3 face, vec3 lower, float weight2) {
  #ifdef MAP_LAYER_SURFACE
    if (facing[1].w >= 0.5 && weight2 > 0.05) {
      vec3 upper = mapFacingLayerNormal1(face);
      lower = composeLayerNormal(face, lower, upper, layerComposition[0].xy * weight2, layerNormalReplaceMask.x);
    }
  #endif
  lower = normalize(lower);
  return facingMask(1, vec3(lower.x, -lower.z, lower.y));
}
#endif

#ifdef MAP_NEW_BLENDING
float bandWeight(float difference, float paint, float rawHeight, float softness, float maskWithHeight) {
  float quarter = softness * 0.25;
  float edge = 0.02 + quarter;
  float crossfade = clamp(0.5 + difference / (2.0 * softness), 0.0, 1.0);
  float high = clamp((clamp(paint + difference * 0.1 + 0.2, 0.0, 1.0) - (0.98 - quarter)) / edge, 0.0, 1.0);
  crossfade = mix(crossfade, 1.0, high);
  float low = clamp((edge - clamp(paint + difference * 0.05 - 0.05, 0.0, 1.0)) / edge, 0.0, 1.0);
  crossfade = mix(crossfade, 0.0, low);
  return clamp(crossfade * mix(0.5, rawHeight, maskWithHeight) * 2.0, 0.0, 1.0);
}

/* What the layers below hand up: their signed paint, its weighted share and their height. */
struct Carry {
  float weight;
  float signedRaw;
  float signedCarry;
  float underHeight;
  float difference;
};

Carry blendBand(Carry below, float paint, float rawHeight, int layer, float softness) {
  Carry result = Carry(0.0, 0.0, 0.0, below.underHeight, 0.0);
  if (paint <= 0.0) return result;
  float signedPaint = 2.0 * paint - 1.0;
  float height = (rawHeight - heightBand[layer].y) * heightBand[layer].x + signedPaint + max(below.signedRaw, 0.0);
  float difference = height - mix(below.signedCarry, below.underHeight, layerMix[layer].x);
  result.weight = bandWeight(difference, paint, rawHeight, softness, heightBand[layer].w);
  result.difference = difference;
  result.signedRaw = signedPaint;
  if (result.weight > 0.05) {
    result.signedCarry = signedPaint * result.weight;
    result.underHeight = mix(below.underHeight, max(below.underHeight, height), result.weight);
  }
  return result;
}
#endif

vec3 combineLayer(vec3 color, vec3 upper, float weight, int layer) {
  float composite = weight > 0.05 ? weight : 0.0;
  if (layerMix[layer].y > 0.0) {
    // The native overlay takes the post-border color, including values above
    // one produced by Mod2x. The sRGB transfer does not clip that range.
    color *= mix(vec3(1.0), sRGBTransferOETF(vec4(upper, 1.0)).rgb * 2.0, composite * layerMix[layer].y);
  }
  return mix(color, upper, composite * layerMix[layer].z);
}

#ifdef MAP_OVERLAY
float overlayAmount(float tintMask, float maskStrength, float layerStrength, float share) {
  float mask = maskStrength > 0.0 ? tintMask : 1.0 - tintMask;
  return mix(1.0, mask, abs(maskStrength)) * layerStrength * share;
}
#endif

/* The composited albedo, and layer 1's coverage. */
vec4 blendHeightLayers() {
  vec3 dx = dFdx(vSourcePosition);
  vec3 dy = dFdy(vSourcePosition);
  // World (Y up) back to Source (Z up).
  vec3 world = mapNormal();
  vec3 normal = vec3(world.x, -world.z, world.y);

  vec4 color1 = sampleLayer(map, 0, vLayerUv01.xy, normal, dx, dy);
  #ifdef MAP_HEIGHT_SLICE_1
    vec4 height1 = sampleHeightArray(float(MAP_HEIGHT_SLICE_1), 0, vLayerUv01.xy, normal, dx, dy);
  #else
    vec4 height1 = sampleLayer(layerHeight1, 0, vLayerUv01.xy, normal, dx, dy);
  #endif
  float tintMask1 = tintMaskOf(height1.g, 0);
  vec3 albedo1 = layerAlbedo(color1.rgb, tintMask1, 0);
  #ifdef SURFACE_CAPTURE_AO_0
    surfacePackedAo.x = SURFACE_CAPTURE_AO_0;
  #endif
  #if MAP_LAYERS == 1
    #ifdef MAP_WETNESS
      wetHeight = wetLayerHeight(height1.r, heightBand[0].xy);
      wetDarkeningStrength = wetDarkening.x;
    #endif
    float vertexMask = layerMask[0].z == 0.0 ? tintMask1 : float(layerMask[0].z == 1.0);
    return vec4(albedo1 * mix(vec3(1.0), vVertexPaint, vertexMask), color1.a);
  #else
  vec4 color2 = sampleLayer(layerColor2, 1, vLayerUv01.zw, normal, dx, dy);
  #ifdef MAP_HEIGHT_SLICE_2
    vec4 height2 = sampleHeightArray(float(MAP_HEIGHT_SLICE_2), 1, vLayerUv01.zw, normal, dx, dy);
  #else
    vec4 height2 = sampleLayer(layerHeight2, 1, vLayerUv01.zw, normal, dx, dy);
  #endif
  float tintMask2 = tintMaskOf(height2.g, 1);
  vec3 albedo2 = layerAlbedo(color2.rgb, tintMask2, 1);
  #if MAP_LAYERS == 3
    vec4 color3 = sampleLayer(layerColor3, 2, vLayerUv23.xy, normal, dx, dy);
    #ifdef MAP_HEIGHT_SLICE_3
      vec4 height3 = sampleHeightArray(float(MAP_HEIGHT_SLICE_3), 2, vLayerUv23.xy, normal, dx, dy);
    #else
      vec4 height3 = sampleLayer(layerHeight3, 2, vLayerUv23.xy, normal, dx, dy);
    #endif
    float tintMask3 = tintMaskOf(height3.g, 2);
    vec3 albedo3 = layerAlbedo(color3.rgb, tintMask3, 2);
  #else
    float tintMask3 = 0.0;
  #endif

  float rawPaint2 = clamp(vPaint.x * 1.1 - 0.05, 0.0, 1.0);
  float rawPaint3 = 0.0;
  #if MAP_LAYERS == 3
    rawPaint3 = clamp(vPaint.y * 1.1 - 0.05, 0.0, 1.0);
  #endif
  vec3 heightWeights = normalize(vec3(max(1.0 - rawPaint2 - rawPaint3, 0.0), rawPaint2, rawPaint3));
  float distance1 = blendHeightSoftness(height1.r * heightBand[0].x, vLayerUv01.xy, 0) * heightWeights.x;
  float distance2 = distance1 + blendHeightSoftness(height2.r * heightBand[1].x, vLayerUv01.zw, 1) * heightWeights.y;
  vec3 lowerNormal = world;
  #ifdef MAP_LAYER_SURFACE
    #if MAP_LAYERS == 3
      if (facing[0].w >= 0.5 || facing[1].w >= 0.5) lowerNormal = mapFacingLayerNormal0(world);
    #else
      if (facing[0].w >= 0.5) lowerNormal = mapFacingLayerNormal0(world);
    #endif
  #endif
  float paint2 = rawPaint2 * facingMask(0, vec3(lowerNormal.x, -lowerNormal.z, lowerNormal.y));
  float baseSoftness2 = max(min(vPaint.w + heightBand[1].z, 1.0), 1e-4) + distance1;
  float softness2 = baseSoftness2 + distance2;
  float weight2;
  float weight3 = 0.0;
  #if MAP_LAYERS == 3
    float distance3 = distance2 + blendHeightSoftness(height3.r * heightBand[2].x, vLayerUv23.xy, 2) * heightWeights.z;
    float softness3 = max(min(vPaint.w + heightBand[2].z, 1.0), 1e-4) + distance3;
  #endif
  #ifdef MAP_NEW_BLENDING
    Carry base = Carry(0.0, 0.0, 0.0, (height1.r - heightBand[0].y) * heightBand[0].x, 0.0);
    Carry second = blendBand(base, paint2, height2.r, 1, softness2);
    weight2 = second.weight;
    #if MAP_LAYERS == 3
      float paint3 = rawPaint3 * thirdLayerFacing(world, lowerNormal, weight2);
      Carry third = blendBand(second, paint3, height3.r, 2, softness3);
      weight3 = third.weight;
    #endif
    #ifdef MAP_LAYER_BEVEL
      mapNewBevel(0, world, paint2, second.difference, max(abs(heightBand[0].x), abs(heightBand[1].x)), softness2, weight2);
      #if MAP_LAYERS == 3
        mapNewBevel(1, world, paint3, third.difference, max(abs(mix(heightBand[0].x, heightBand[1].x, weight2)),
          abs(heightBand[2].x)), softness3, weight3);
      #endif
    #endif
    #ifdef MAP_BORDER_ROUGHNESS
      borderAmount2 = mapNewBorder(0, paint2, second.difference, max(abs(heightBand[0].x), abs(heightBand[1].x)),
        softness2, weight2, mix(0.5, height2.r, heightBand[1].w), 1.0);
      #if MAP_LAYERS == 3
        borderAmount3 = mapNewBorder(1, paint3, third.difference,
          max(abs(mix(heightBand[0].x, heightBand[1].x, weight2)), abs(heightBand[2].x)),
          softness3, weight3, mix(0.5, height3.r, heightBand[2].w), 1.0);
      #endif
    #endif
  #else
    // Overlapping height bands, the upper one placed by the paint.
    float zero1 = heightBand[0].y + distance1 * 0.5;
    float zero2 = heightBand[1].y + distance2 * 0.5;
    float scale1 = heightBand[0].x + baseSoftness2;
    float scale2 = heightBand[1].x + softness2;
    float span2 = heightBand[1].x - softness2;
    if (span2 == 0.0) span2 = 1e-4;
    float below = (height1.r - zero1) * scale1;
    float offset2 = mix(-zero1 * scale1 - (1.0 - zero2) * scale2 - softness2, (1.0 - zero1) * scale1 + zero2 * scale2, paint2);
    float above = (height2.r - zero2) * span2 + offset2;
    vec2 overlap = max(vec2(below, above) - max(below, above) + softness2, vec2(0.0));
    weight2 = clamp(overlap.y / (overlap.x + 1e-4 + overlap.y) * mix(0.5, height2.r, heightBand[1].w) * 2.0, 0.0, 1.0);
    #ifdef MAP_LAYER_SURFACE
      layerNormalReplaceMask.x = clamp(zero2 + above - below, 0.0, 1.0);
    #endif
    #if MAP_LAYERS == 3
      float paint3 = rawPaint3 * thirdLayerFacing(world, lowerNormal, weight2);
      float zero3 = heightBand[2].y + distance3 * 0.5;
      float scale3 = heightBand[2].x + softness3;
      float span3 = heightBand[2].x - softness3;
      if (span3 == 0.0) span3 = 1e-4;
      float offset3 = mix(-zero1 * scale1 - (1.0 - zero3) * scale3 - softness3, (1.0 - zero1) * scale1 + zero3 * scale3, paint3);
      float above3 = (height3.r - zero3) * span3 + offset3;
      float second = (height2.r - zero2) * span2;
      float lower = weight2 > 0.05 ? mix(below, second, weight2) : below;
      vec3 overlap3 = max(vec3(below, second + offset2, above3) - max(lower, above3) + softness3, vec3(0.0));
      weight3 = clamp(overlap3.z / (overlap3.x + 1e-4 + overlap3.y + overlap3.z) * mix(0.5, height3.r, heightBand[2].w) * 2.0, 0.0, 1.0);
      #ifdef MAP_LAYER_SURFACE
        layerNormalReplaceMask.y = clamp(zero3 + above3 - lower, 0.0, 1.0);
      #endif
    #endif
    #ifdef MAP_LAYER_BEVEL
      mapOldBevel(0, world, paint2, vec3(height1.r - zero1, scale1, 0.0),
        vec3(height2.r - zero2, span2, offset2), softness2, weight2);
      #if MAP_LAYERS == 3
        mapOldBevel(1, world, paint3,
          vec3(mix(height1.r - zero1, height2.r - zero2, weight2), mix(scale1, span2, weight2), weight2 > 0.05 ? offset2 * weight2 : 0.0),
          vec3(height3.r - zero3, span3, offset3), softness3, weight3);
      #endif
    #endif
    #ifdef MAP_BORDER_ROUGHNESS
      borderAmount2 = mapOldBorder(0, paint2, vec3(height1.r - zero1, scale1, 0.0),
        vec3(height2.r - zero2, span2, offset2), softness2, mix(0.5, height2.r, heightBand[1].w), 1.0);
      #if MAP_LAYERS == 3
        borderAmount3 = mapOldBorder(1, paint3,
          vec3(mix(height1.r - zero1, height2.r - zero2, weight2), mix(scale1, span2, weight2), weight2 > 0.05 ? offset2 * weight2 : 0.0),
          vec3(height3.r - zero3, span3, offset3), softness3, mix(0.5, height3.r, heightBand[2].w), 1.0);
      #endif
    #endif
  #endif

  // The native shader retains raw height G until it evaluates the upper
  // surface. The seam and the later weighted vertex tint use that same mask.
  tintMask2 = weight2 > 0.05 ? tintMask2 : height2.g;
  #if MAP_LAYERS == 3
    tintMask3 = weight3 > 0.05 ? tintMask3 : height3.g;
  #endif
  #ifdef MAP_BORDER_ROUGHNESS
    float tint12 = mix(tintMask1, tintMask2, weight2);
    float borderMask2 = mix(1.0, tint12, borderLayer[0].z);
    #ifdef MAP_BORDER_COLOR
      albedo1 = tintBorder(albedo1, borderColor[0], borderAmount2.x, borderMask2);
      albedo2 = tintBorder(albedo2, borderColor[0], borderAmount2.y, borderMask2);
      borderAmount2 *= borderRoughnessEnabled.x;
    #endif
    borderAmount2 *= borderMask2;
  #endif
  vec3 color = combineLayer(albedo1, albedo2, weight2, 1);
  #if MAP_LAYERS == 3
    #ifdef MAP_BORDER_ROUGHNESS
      float borderMask3 = mix(1.0, mix(tint12, tintMask3, weight3), borderLayer[1].z);
      #ifdef MAP_BORDER_COLOR
        color = tintBorder(color, borderColor[1], borderAmount3.x, borderMask3);
        albedo3 = tintBorder(albedo3, borderColor[1], borderAmount3.y, borderMask3);
        borderAmount3 *= borderRoughnessEnabled.y;
      #endif
      borderAmount3 *= borderMask3;
    #endif
    color = combineLayer(color, albedo3, weight3, 2);
  #endif
  float share2 = weight2 * (1.0 - weight3);
  float share1 = clamp(1.0 - share2 - weight3, 0.0, 1.0);
  #ifdef MAP_WETNESS
    wetHeight = mix(wetLayerHeight(height1.r, heightBand[0].xy), wetLayerHeight(height2.r, heightBand[1].xy),
      weight2 > 0.05 ? weight2 : 0.0);
    wetDarkeningStrength = mix(wetDarkening.x, wetDarkening.y, share2 * layerMix[1].z);
    #if MAP_LAYERS == 3
      wetHeight = mix(wetHeight, wetLayerHeight(height3.r, heightBand[2].xy), weight3 > 0.05 ? weight3 : 0.0);
      wetDarkeningStrength = mix(wetDarkeningStrength, wetDarkening.z, weight3 * layerMix[2].z);
    #endif
  #endif
  #ifdef MAP_SURFACE_LAYERS
    surfaceWeights = vec3(share1, share2, weight3);
  #endif
  #ifdef MAP_ENVIRONMENT_AO
    environmentAoWeights = vec2(weight2, weight3);
  #endif
  #ifdef SURFACE_CAPTURE_AO_1
    surfacePackedAo.y = SURFACE_CAPTURE_AO_1;
  #endif
  #ifdef SURFACE_CAPTURE_AO_2
    surfacePackedAo.z = SURFACE_CAPTURE_AO_2;
  #endif

  #ifdef MAP_OVERLAY
    float amount = overlayAmount(tintMask1, overlayMaskStrength.x, overlayLayerStrength.x, share1)
      + overlayAmount(tintMask2, overlayMaskStrength.y, overlayLayerStrength.y, share2);
    #if MAP_LAYERS == 3
      amount += overlayAmount(tintMask3, overlayMaskStrength.z, overlayLayerStrength.z, weight3);
    #endif
    vec3 overlay = sampleLayer(overlayMap, 3, vLayerUv23.zw, normal, dx, dy).rgb * 2.0 - 1.0;
    if (amount > 0.0) {
      float brightness = overlayContrast.y;
      float darkness = overlayContrast.x;
      vec3 factor = max(vec3(0.0), vec3(1.0)
        + (vec3(1.0) - pow(max(vec3(1.0) - max(vec3(0.0), overlay), vec3(1e-9)), vec3(brightness))) * brightness
        + (pow(max(vec3(1.0) + min(vec3(0.0), overlay), vec3(1e-9)), vec3(darkness)) - vec3(1.0)) * darkness);
      color *= mix(vec3(1.0), factor, amount);
    }
  #endif

  // Which layers take the painted colour: inside their tint mask, everywhere, or never.
  float masked = tintMask1 * share1 + tintMask2 * share2;
  float unmasked = step(0.5, layerMask[0].z) * share1 + step(0.5, layerMask[1].z) * share2;
  float enabled = step(layerMask[0].z, 1.5) * share1 + step(layerMask[1].z, 1.5) * share2;
  #if MAP_LAYERS == 3
    masked += tintMask3 * weight3;
    unmasked += step(0.5, layerMask[2].z) * weight3;
  #endif
  float vertexMask = clamp(unmasked + masked, 0.0, 1.0) * enabled;
  #if MAP_LAYERS == 3
    vertexMask += step(layerMask[2].z, 1.5) * weight3;
  #endif
  return vec4(color * mix(vec3(1.0), vVertexPaint, clamp(vertexMask, 0.0, 1.0)), color1.a);
  #endif
}
`;

const MASK_BLEND = `
uniform sampler2D layerColor2;
uniform vec3 tint1;
uniform vec3 tint2;
#ifdef MAP_MASK_TEXTURE
  uniform sampler2D blendMask;
  uniform vec4 maskChannel;
  uniform vec3 maskSoftness;  // constant, weight of the mask's red, weight of the paint's alpha
  uniform vec3 border;        // offset, softness, strength
  uniform vec3 borderTint;
#endif

float modulate(float paint, float mask, float softness) {
  return smoothstep(max(0.0, mask - softness), min(1.0, mask + softness), paint);
}

vec4 blendMaskedLayers() {
  vec4 color1 = texture2D(map, vLayerUv01.xy);
  vec4 color2 = texture2D(layerColor2, vLayerUv01.zw);
  vec3 first = color1.rgb * tint1;
  vec3 second = color2.rgb * tint2;
  #ifdef SURFACE_CAPTURE_AO_0
    surfacePackedAo.x = SURFACE_CAPTURE_AO_0;
  #endif
  #ifdef SURFACE_CAPTURE_AO_1
    surfacePackedAo.y = SURFACE_CAPTURE_AO_1;
  #endif
  float factor = vPaint.x;
  #ifdef MAP_MASK_TEXTURE
    vec4 texel = texture2D(blendMask, vLayerUv23.xy);
    float mask = dot(texel, maskChannel);
    float softness = max(maskSoftness.x + maskSoftness.y * texel.r + maskSoftness.z * max(vPaint.a, 0.1), 1e-4);
    factor = modulate(vPaint.x, mask, softness);
    // A tinted rim on layer 1 along the seam.
    float edge = modulate(clamp(vPaint.x + border.x, 0.0, 1.0), mask, max(border.y, 1e-4));
    first *= mix(vec3(1.0), borderTint, (1.0 - abs(2.0 * edge - 1.0)) * border.z);
  #endif
  #ifdef MAP_SURFACE_LAYERS
    surfaceWeights = vec3(1.0 - factor, factor, 0.0);
  #endif
  return vec4(mix(first, second, factor), color1.a);
}
`;

export function fragmentPars(defines: Readonly<Record<string, unknown>>): string {
  const has = (name: string) => defines[name] !== undefined;
  return `
uniform float mapReflectance;
#ifdef MAP_TINT_MASK
  uniform sampler2D tintMask;
#endif
varying vec4 vTint;
varying vec3 vMapView;
vec3 mapTint(vec2 uv) {
  #ifdef MAP_TINT_MASK
    return mix(vec3(1.0), vTint.rgb, texture2D(tintMask, uv).r);
  #else
    return vTint.rgb;
  #endif
}
#if defined(MAP_SELF_ILLUM) || defined(MAP_WATER_FOAM) || defined(MAP_WETNESS)
  uniform float mapMaterialTime;
#endif
#ifdef MAP_GLASS
  uniform sampler2D mapGlassTint;
  uniform vec2 mapGlassOpacity;
  uniform float mapGlassRoughness;
  vec3 mapGlassNormal;
  float mapPaneRoughness;
  float mapGlassDust;
#endif
#ifdef MAP_PARALLAX
  vec3 mapParallaxEmission;
  float mapParallaxMask;
#endif
#ifdef MAP_METALNESS
  uniform float mapMetalness;
#endif
#ifdef MAP_SURFACE_LAYERS
  vec3 surfaceWeights = vec3(1.0, 0.0, 0.0);
  vec3 surfacePackedAo;
#endif
#ifdef MAP_ENVIRONMENT_AO
  vec2 environmentAoWeights = vec2(0.0);
#endif
#if defined(MAP_BLEND_HEIGHT) || defined(MAP_SURFACE_PROJECTED) || defined(MAP_WETNESS)
  varying vec3 vSourcePosition;
#endif
#ifdef MAP_PAINT
  varying vec4 vPaint;
#endif
#ifdef MAP_LAYER_UVS
  varying vec4 vLayerUv01;
  varying vec4 vLayerUv23;
#endif
#ifdef MAP_DECAL
  uniform sampler2D decalMap;
  uniform float decalMultiply;
  varying vec2 vDecalUv;
#endif
${TONEMAP}${LIGHT}
  ${has('MAP_AUTHORED_ALPHA_EDGE') ? 'uniform float mapAlphaEdgeStrength;' : ''}
  ${has('MAP_TWO_TEXTURE') ? 'uniform sampler2D mapSecondTexture;' : ''}
  ${has('MAP_WETNESS') ? MAP_PUDDLE_DIFFUSE_GLSL : ''}
${has('MAP_BAKED_LOCAL_LIGHTS') ? MAP_BAKED_LOCAL_LIGHTS_GLSL + `
vec3 mapLocalContribution(vec3 normal, float roughness, vec3 f0, vec3 albedo
  #ifdef MAP_WETNESS
    , vec3 ambientNormal, float puddleScattering
  #endif
  #ifdef MAP_TRANSMISSIVE
    , vec3 transmissiveNormal, out vec3 transmitted
  #endif
) {
  #ifdef MAP_TRANSMISSIVE
    transmitted = vec3(0.0);
  #endif
  if (mapLocalLightCount == 0) return vec3(0.0);
  vec3 diffuse, specular;
  vec3 view = mapViewDirection();
  #ifdef MAP_LIGHT_LIGHTMAP
    vec4 shadow = texture2D(shadowMap, vLightmapUv);
  #else
    // This batch has no per-light mask. The authored light volume still clips it.
    vec4 shadow = vec4(0.0);
  #endif
  mapBakedLocalLights(mapWorldPosition(), normal, view, roughness, f0,
    #ifdef MAP_WETNESS
      ambientNormal, puddleScattering,
    #endif
    shadow, diffuse, specular
    #ifdef MAP_TRANSMISSIVE
      , transmissiveNormal, transmitted
    #endif
  );
  return albedo * diffuse + specular;
}
` : ''}
${has('MAP_SMOKE_SHADOWS') ? SMOKE_SUN_SHADOWS : ''}
${has('MAP_LOCAL_REFLECTION') ? MAP_LOCAL_IBL_GLSL : ''}${has('MAP_FOG') ? MAP_FOG_GLSL : ''}
${has('MAP_ENVIRONMENT_BRDF') ? ENVIRONMENT_BRDF : ''}
${has('MAP_PLAYER_SHADOWS') ? PLAYER_SUN_SHADOW_GLSL : ''}
${has('MAP_DYNAMIC_LIGHTS') ? DYNAMIC_POINT_LIGHT_GLSL : ''}
${has('MAP_PIXEL_PROBES') ? MAP_ACTOR_PROBES + DIRECTIONAL_ACTOR_PROBES + `
// Foliage samples both sides. Elsewhere the front face keeps the vertex light baked along its normal.
vec4 mapPixelProbeLight(vec4 baked, vec3 normal) {
  #ifndef MAP_FOLIAGE_SURFACE
    if (gl_FrontFacing) return baked;
  #endif
  return actorProbeBoxCount > 0 ? sampleDirectionalActorProbe(mapWorldPosition(), normal) : baked;
}
` : ''}
vec4 mapSurfaceLighting(vec3 normal) {
  #ifdef MAP_PIXEL_PROBES
    return mapPixelProbeLight(mapLighting(), normal);
  #else
    return mapLighting();
  #endif
}
float mapSunVisibility(float baked, float noL, vec3 geometricNormal) {
  if (noL <= 0.0 || baked <= 0.001) return baked;
  #ifdef MAP_PLAYER_SHADOWS
    if (playerSunShadowEnabled) baked = min(baked, samplePlayerSunShadow(mapWorldPosition(), geometricNormal));
  #endif
  #ifdef MAP_SMOKE_SHADOWS
    if (smokeShadowCount > 0) baked *= smokeSunTransmission();
  #endif
  return baked;
}
vec3 mapPointLighting(vec3 normal) {
  vec3 irradiance = vec3(0.0);
  #ifdef MAP_DYNAMIC_LIGHTS
    if (uDynamicPointCount > 0) irradiance = evaluateDynamicPointLights(mapWorldPosition(), normal);
  #endif
  return irradiance;
}`;
}

/**
 * The composites declare their own uniforms and sample `map`, so they go after
 * Three's `map_pars_fragment`, which declares it.
 */
export const FRAGMENT_COMPOSITES = `
#include <clipping_planes_pars_fragment>
#ifdef MAP_BLEND_HEIGHT
${HEIGHT_BLEND}
#endif
#ifdef MAP_BLEND_MASK
${MASK_BLEND}
#endif
#ifdef MAP_WATER
${MAP_WATER_GLSL}
#endif
#ifdef MAP_SELF_ILLUM
uniform sampler2D selfIllumMask;
uniform vec3 selfIllumTint;
uniform vec3 selfIllumLevels; // albedo factor, scale, brightness in stops
uniform vec2 selfIllumScroll;
#ifdef MAP_SELF_ILLUM_UV2
  varying vec2 vSelfIllumUv;
#endif
vec3 mapSelfIllumination(vec3 baseColor) {
  #ifdef MAP_SELF_ILLUM_UV2
    vec2 uv = vSelfIllumUv;
  #else
    vec2 uv = vMapUv;
  #endif
  vec4 maskSample = texture2D(selfIllumMask, uv + fract(mapMaterialTime * selfIllumScroll));
  #ifdef MAP_SELF_ILLUM_MASK_RED
    vec3 mask = vec3(maskSample.r);
  #else
    vec3 mask = maskSample.rgb;
  #endif
  return mask * selfIllumTint * mix(vec3(1.0), baseColor, selfIllumLevels.x)
    * selfIllumLevels.y * exp2(selfIllumLevels.z);
}
#endif
${FOLIAGE_TRANSMISSION_GLSL}
#ifdef MAP_GLASS
${MAP_GLASS_GLSL}
vec3 glassSunReflection(vec3 n, vec3 view, float noV) {
  float noL = dot(n, sunDirection);
  if (noL <= 0.0 || noV <= 0.0) return vec3(0.0);
  float visible = mapSunVisibility(mapSurfaceLighting(n).a, noL, n);
  if (visible <= 0.0) return vec3(0.0);
  vec3 halfVector = normalize(sunDirection + view);
  float noH = clamp(dot(n, halfVector), 0.0, 1.0);
  float roughness = max(mapPaneRoughness, 0.04);
  float alpha = roughness * roughness;
  float projected = alpha * noH;
  float distribution = min(alpha / (1.0 - noH * noH + projected * projected), 453.5);
  float smith = (roughness + 1.0) * (roughness + 1.0) * 0.125;
  float visibility = 0.25 / max(mix(noL, 1.0, smith) * mix(noV, 1.0, smith), 1e-4);
  return sunColor * (visible * noL * distribution * distribution * visibility * glassFresnel(dot(view, halfVector)));
}

vec4 shadeGlass(vec3 dust, vec3 face, float facingOpacity) {
  vec3 view = mapViewDirection();
  vec3 n = mapGlassNormal;
  float noV = clamp(dot(n, view), 0.0, 1.0);
  float f = glassFresnel(noV);
  float geometric = max(0.0, dot(view, face));
  vec3 tint = texture2D(mapGlassTint, vMapUv).rgb * vTint.rgb;
  vec4 transmitted = glassTransmission(tint, noV, geometric, facingOpacity);
  vec3 surface = facingOpacity * dust + glassSunReflection(n, view, noV)
    + glassAdditiveTint(tint, transmitted.rgb, facingOpacity, dust);
  #ifdef MAP_LOCAL_REFLECTION
    surface += f * sampleSurfaceReflection(mapWorldPosition(), reflect(-view, n), n, mapPaneRoughness, 0.0, mapSurfaceLighting(n).rgb);
  #endif
  #ifdef MAP_FOG
    vec4 fog = mapFogTransfer(mapWorldPosition(), cameraPosition);
    surface = surface * fog.a + (1.0 - transmitted.w) * fog.rgb;
  #endif
  float alpha = max(1.0 - transmitted.w, 0.0);
  return vec4(mapTonemap(surface / max(alpha, 1e-6)), mapOutputLinear ? alpha : 1.0 - pow(1.0 - alpha, 1.0 / 2.2));
}
#endif
`;

export const FRAGMENT_ALBEDO = `
#if defined(MAP_BLEND_HEIGHT)
  diffuseColor *= blendHeightLayers();
#elif defined(MAP_BLEND_MASK)
  diffuseColor *= blendMaskedLayers();
#elif defined(MAP_TWO_TEXTURE)
  diffuseColor *= texture2D(map, vLayerUv01.xy) * texture2D(mapSecondTexture, vLayerUv01.zw);
#else
  #include <map_fragment>
  #ifdef MAP_GLASS
    mapGlassDust = diffuseColor.a;
  #endif
  #ifdef MAP_PARALLAX
    diffuseColor.rgb = mapParallax(diffuseColor.rgb);
  #endif
  #ifdef SURFACE_CAPTURE_AO_0
    surfacePackedAo.x = SURFACE_CAPTURE_AO_0;
  #endif
#endif
`;

export const FRAGMENT_TINT = `
// A height blend has tinted each of its layers already.
#if !defined(MAP_BLEND_HEIGHT) && !defined(MAP_GLASS)
  #ifdef MAP_BLEND_MASK
    diffuseColor.rgb *= mapTint(vLayerUv01.xy);
  #else
    diffuseColor.rgb *= mapTint(vMapUv);
  #endif
#endif
#ifdef MAP_TINT_COVERAGE
  diffuseColor.a *= vTint.a;
#endif
#ifdef MAP_DECAL
  vec4 decal = texture2D(decalMap, vDecalUv);
  diffuseColor.rgb = mix(mix(diffuseColor.rgb, decal.rgb, decal.a), diffuseColor.rgb * decal.rgb, decalMultiply);
#endif
`;

export const FRAGMENT_OUTPUT = `
#if defined(MAP_WATER)
  gl_FragColor = shadeWater();
#else
  #ifdef MAP_GLASS
    vec3 mapGlassFace = mapNormal();
    mapGlassNormal = mapGlassFace;
    mapPaneRoughness = mapGlassRoughness;
  #endif
  #if defined(MAP_MODULATE)
    // Coverage fades the factor towards the value that leaves the pixel alone.
    outgoingLight = mix(vec3(MAP_MODULATE), outgoingLight, diffuseColor.a);
  #else
    #if defined(MAP_LIGHT_LIGHTMAP) || defined(MAP_LIGHT_VERTEX) || defined(MAP_BAKED_LOCAL_LIGHTS)
      #ifdef MAP_GLASS
        vec3 normal = mapGlassFace;
      #else
        vec3 normal = mapNormal();
      #endif
      float metalness = 0.0;
      #ifdef MAP_METALNESS
        #ifdef MAP_METALNESS_TEXTURE
          metalness = diffuseColor.a;
        #else
          metalness = mapMetalness;
        #endif
        #ifdef MAP_PARALLAX
          metalness *= mapParallaxMask;
        #endif
      #endif
      #ifdef MAP_SURFACE_LAYERS
        outgoingLight = shadeMappedSurface(outgoingLight, normal, metalness);
      #else
        vec4 light = mapSurfaceLighting(normal);
        #ifdef MAP_FOLIAGE_SURFACE
          vec2 foliageLighting = mapFoliageVertexResponse();
          light.rgb *= foliageLighting.x;
          outgoingLight *= foliageLighting.y;
        #endif
        float lambert = max(dot(normal, sunDirection), 0.0);
        float sunVisibility = mapSunVisibility(light.a, lambert, normal);
        vec3 pointLight = mapPointLighting(normal);
        #if defined(MAP_METALNESS) && defined(MAP_LOCAL_REFLECTION)
          vec3 view = mapViewDirection();
          vec3 f0 = mix(vec3(mapReflectance), outgoingLight, metalness);
          #ifdef MAP_ENVIRONMENT_BRDF
            vec3 multi;
            vec3 f = mapEnvironmentBrdf(f0, dot(view, normal), 0.5, multi);
            vec3 ray = mapSpecularDirection(normal, view, 0.5);
          #else
            vec3 multi = vec3(0.0);
            vec3 f = mapEnvironmentFresnel(f0, dot(view, normal), 0.5);
            vec3 ray = reflect(-view, normal);
          #endif
          vec3 reflection = sampleSurfaceReflection(mapWorldPosition(), ray, normal, 0.5, metalness, light.rgb);
          outgoingLight = outgoingLight * (1.0 - metalness)
            * (max(1.0 - f - multi, 0.0) * light.rgb + sunColor * lambert * sunVisibility + pointLight)
            + f * reflection + multi * light.rgb;
        #else
          outgoingLight *= light.rgb + sunColor * lambert * sunVisibility + pointLight;
        #endif
        #ifdef MAP_TRANSMISSIVE
          vec3 localTransmitted = vec3(0.0);
        #endif
        #ifdef MAP_BAKED_LOCAL_LIGHTS
          vec3 localDiffuse = diffuseColor.rgb * (1.0 - metalness);
          #ifdef MAP_FOLIAGE_SURFACE
            localDiffuse *= foliageLighting.y;
          #endif
          outgoingLight += mapLocalContribution(normal, 0.5, mix(vec3(mapReflectance), diffuseColor.rgb, metalness),
            localDiffuse
            #ifdef MAP_TRANSMISSIVE
              , normal, localTransmitted
            #endif
          );
        #endif
        #ifdef MAP_TRANSMISSIVE
          outgoingLight += mapFoliageTransmission(diffuseColor.rgb, normal, light.a, localTransmitted);
        #endif
      #endif
    #endif
    #ifdef MAP_SELF_ILLUM
      outgoingLight += mapSelfIllumination(diffuseColor.rgb);
    #endif
    #ifdef MAP_PARALLAX
      outgoingLight += mapParallaxEmission * mapTint(vMapUv);
    #endif
  #endif
  #ifdef MAP_GLASS
    float opacity = mix(mapGlassOpacity.x, mapGlassOpacity.y, clamp(mapGlassDust * vTint.a, 0.0, 1.0));
    gl_FragColor = shadeGlass(outgoingLight, mapGlassFace, opacity);
  #else
    #ifdef MAP_FOG
      vec4 fog = mapFogTransfer(mapWorldPosition(), cameraPosition);
      #ifdef MAP_MODULATE
        outgoingLight = mix(vec3(MAP_MODULATE), outgoingLight, fog.a);
      #elif defined(MAP_ADDITIVE)
        outgoingLight *= fog.a;
      #else
        outgoingLight = outgoingLight * fog.a + fog.rgb;
      #endif
    #endif
    #ifndef MAP_MODULATE
      outgoingLight = mapTonemap(outgoingLight);
    #endif
    #include <opaque_fragment>
  #endif
#endif
`;

/* ── 2D sky ───────────────────────────────────────────────────────────── */

export const BACKDROP_VERTEX = `
varying vec3 vDirection;
void main() {
  vDirection = position;
  // Rotation only, and on the far plane whatever the camera's range.
  gl_Position = (projectionMatrix * vec4(mat3(viewMatrix) * position, 1.0)).xyww;
}
`;

export const BACKDROP_FRAGMENT = `
${TONEMAP}${SKY_CUBE}${SKY_BACKDROP_GLSL}
#ifdef MAP_FOG
${MAP_FOG_GLSL}
uniform vec3 mapSkyAtmosphereEye;
uniform float mapHorizonFogDistance;
#endif
varying vec3 vDirection;
void main() {
  vec3 direction = normalize(vDirection);
  vec3 colour = mapBackdropRadiance(direction);
  #ifdef MAP_FOG
    colour = applyMapFog(colour, mapSkyAtmosphereEye + direction * mapHorizonFogDistance, mapSkyAtmosphereEye);
  #endif
  gl_FragColor = vec4(mapTonemap(colour), 1.0);
  #include <colorspace_fragment>
}
`;
