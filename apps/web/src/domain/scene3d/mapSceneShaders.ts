import { SMOKE_SUN_SHADOWS } from './smokeSunShadows';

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

/** `direction` is in world space (Y up); the cube is stored with Z up. */
const SKY_CUBE = `
uniform samplerCube skyCube;
uniform vec3 skyIntensity;
uniform vec2 skyYaw;
vec3 sampleSky(vec3 direction) {
  vec3 v = vec3(direction.x, -direction.z, direction.y);
  vec3 turned = vec3(skyYaw.x * v.x + skyYaw.y * v.y, -skyYaw.y * v.x + skyYaw.x * v.y, v.z);
  return textureCube(skyCube, turned).rgb * skyIntensity;
}
`;

/* ── vertex ───────────────────────────────────────────────────────────── */

export const VERTEX_PARS = `
attribute vec4 tint;
uniform vec4 uvTransform;
uniform float depthLift;
varying vec4 vTint;
varying vec3 vMapView;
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
#ifdef MAP_BLEND_HEIGHT
  attribute vec4 mapColor;
  uniform vec3 colorTint;
  varying vec3 vVertexPaint;
#endif
#if defined(MAP_BLEND_HEIGHT) || defined(MAP_SURFACE_PROJECTED)
  uniform vec3 gridOrigin;
  uniform vec3 gridStep;
  varying vec3 vSourcePosition;
#endif
#ifdef MAP_DECAL
  varying vec2 vDecalUv;
#endif
#ifdef MAP_WATER
  varying vec3 vWorld;
#endif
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
  vLayerUv23 = vec4(layerUv[2], layerUv[3]);
#endif
#ifdef MAP_BLEND_HEIGHT
  // The painted colour is stored as it is used, not sRGB encoded.
  vVertexPaint = colorTint * mix(vec3(1.0), mapColor.rgb, mapColor.a);
#endif
#if defined(MAP_BLEND_HEIGHT) || defined(MAP_SURFACE_PROJECTED)
  vSourcePosition = position * gridStep + gridOrigin;
#endif
`;

// The lift is along the view ray, so the vertex covers the same pixels at a
// nearer depth.
export const VERTEX_PROJECT = `
#include <project_vertex>
vMapView = -mvPosition.xyz;
gl_Position = projectionMatrix * vec4(mvPosition.xyz * (1.0 - depthLift / length(mvPosition.xyz)), 1.0);
#ifdef MAP_WATER
  vWorld = (modelMatrix * vec4(transformed, 1.0)).xyz;
#endif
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
/* The flat face normal in world space, towards the viewer. */
vec3 mapNormal() {
  return normalize(cross(dFdx(vMapView), dFdy(vMapView))) * mat3(viewMatrix);
}
/* Irradiance in rgb and the visible share of the sun. */
vec4 mapLighting() {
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
    return vec4(mix(baked.rgb, vMapLight.rgb, unbaked), baked.a);
  #elif defined(MAP_LIGHT_VERTEX)
    return vMapLight;
  #else
    return vec4(1.0, 1.0, 1.0, 0.0);
  #endif
}
`;

const HEIGHT_BLEND = `
uniform sampler2D layerColor2;
uniform sampler2D layerHeight1;
uniform sampler2D layerHeight2;
#if MAP_LAYERS == 3
  uniform sampler2D layerColor3;
  uniform sampler2D layerHeight3;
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
uniform vec4 layerMix[3];     // underlying influence, colour overlay, colour replace, model tint
uniform vec4 layerMask[3];    // tint mask contrast and brightness, vertex colour mode
uniform vec4 correctRows[9];
uniform vec4 tintedRows[9];
uniform vec4 facing[2];       // direction of layers 2 and 3, and whether it applies
uniform vec2 facingRange[2];  // spread and softness
uniform float modelTintAmount;
varying vec3 vVertexPaint;

const vec3 LUMA = vec3(0.2125, 0.7154, 0.0721);

/* A mesh coordinate set, or for set 0 a projection along the axis the face looks at. */
vec4 sampleLayer(sampler2D map, int layer, vec2 meshUv, vec3 normal, vec3 dx, vec3 dy) {
  // One return: Direct3D's compiler warns about an early one.
  vec4 texel = vec4(0.0);
  if (layerSet[layer] > 0.5) {
    texel = texture2D(map, meshUv);
  } else {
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
    texel = textureGrad(map, vec2(dot(rowU, vec3(uv, 1.0)), dot(rowV, vec3(uv, 1.0))),
      vec2(dot(rowU.xy, uvDx), dot(rowV.xy, uvDx)), vec2(dot(rowU.xy, uvDy), dot(rowV.xy, uvDy)));
  }
  return texel;
}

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

float facingMask(int index, vec3 normal) {
  if (facing[index].w < 0.5) return 1.0;
  float towards = dot(facing[index].xyz, normal);
  return clamp(((towards - 1.0) + facingRange[index].x * 2.0) / (max(facingRange[index].y, 1e-4) * 2.0) + 0.5, 0.0, 1.0);
}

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
};

Carry blendBand(Carry below, float paint, float rawHeight, int layer, float softness) {
  Carry result = Carry(0.0, 0.0, 0.0, below.underHeight);
  if (paint <= 0.0) return result;
  float signedPaint = 2.0 * paint - 1.0;
  float height = (rawHeight - heightBand[layer].y) * heightBand[layer].x + signedPaint + max(below.signedRaw, 0.0);
  float difference = height - mix(below.signedCarry, below.underHeight, layerMix[layer].x);
  result.weight = bandWeight(difference, paint, rawHeight, softness, heightBand[layer].w);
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
    color *= mix(vec3(1.0), sRGBTransferOETF(vec4(clamp(upper, 0.0, 1.0), 1.0)).rgb * 2.0, composite * layerMix[layer].y);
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
  vec4 height1 = sampleLayer(layerHeight1, 0, vLayerUv01.xy, normal, dx, dy);
  vec4 color2 = sampleLayer(layerColor2, 1, vLayerUv01.zw, normal, dx, dy);
  vec4 height2 = sampleLayer(layerHeight2, 1, vLayerUv01.zw, normal, dx, dy);
  float tintMask1 = tintMaskOf(height1.g, 0);
  float tintMask2 = tintMaskOf(height2.g, 1);
  vec3 albedo1 = layerAlbedo(color1.rgb, tintMask1, 0);
  vec3 albedo2 = layerAlbedo(color2.rgb, tintMask2, 1);
  #if MAP_LAYERS == 3
    vec4 color3 = sampleLayer(layerColor3, 2, vLayerUv23.xy, normal, dx, dy);
    vec4 height3 = sampleLayer(layerHeight3, 2, vLayerUv23.xy, normal, dx, dy);
    float tintMask3 = tintMaskOf(height3.g, 2);
    vec3 albedo3 = layerAlbedo(color3.rgb, tintMask3, 2);
  #else
    float tintMask3 = 0.0;
  #endif

  float paint2 = clamp(vPaint.x * 1.1 - 0.05, 0.0, 1.0) * facingMask(0, normal);
  float softness2 = max(min(vPaint.w + heightBand[1].z, 1.0), 1e-4);
  float weight2;
  float weight3 = 0.0;
  #if MAP_LAYERS == 3
    float paint3 = clamp(vPaint.y * 1.1 - 0.05, 0.0, 1.0) * facingMask(1, normal);
    float softness3 = max(min(vPaint.w + heightBand[2].z, 1.0), 1e-4);
  #endif
  #ifdef MAP_NEW_BLENDING
    Carry base = Carry(0.0, 0.0, 0.0, (height1.r - heightBand[0].y) * heightBand[0].x);
    Carry second = blendBand(base, paint2, height2.r, 1, softness2);
    weight2 = second.weight;
    #if MAP_LAYERS == 3
      weight3 = blendBand(second, paint3, height3.r, 2, softness3).weight;
    #endif
  #else
    // Overlapping height bands, the upper one placed by the paint.
    float zero1 = heightBand[0].y;
    float zero2 = heightBand[1].y;
    float scale1 = heightBand[0].x + softness2;
    float scale2 = heightBand[1].x + softness2;
    float span2 = heightBand[1].x - softness2;
    if (span2 == 0.0) span2 = 1e-4;
    float below = (height1.r - zero1) * scale1;
    float offset2 = mix(-zero1 * scale1 - (1.0 - zero2) * scale2 - softness2, (1.0 - zero1) * scale1 + zero2 * scale2, paint2);
    float above = (height2.r - zero2) * span2 + offset2;
    vec2 overlap = max(vec2(below, above) - max(below, above) + softness2, vec2(0.0));
    weight2 = clamp(overlap.y / (overlap.x + 1e-4 + overlap.y) * mix(0.5, height2.r, heightBand[1].w) * 2.0, 0.0, 1.0);
    #if MAP_LAYERS == 3
      float zero3 = heightBand[2].y;
      float scale3 = heightBand[2].x + softness3;
      float span3 = heightBand[2].x - softness3;
      if (span3 == 0.0) span3 = 1e-4;
      float offset3 = mix(-zero1 * scale1 - (1.0 - zero3) * scale3 - softness3, (1.0 - zero1) * scale1 + zero3 * scale3, paint3);
      float above3 = (height3.r - zero3) * span3 + offset3;
      float second = (height2.r - zero2) * span2;
      float lower = weight2 > 0.05 ? mix(below, second, weight2) : below;
      vec3 overlap3 = max(vec3(below, second + offset2, above3) - max(lower, above3) + softness3, vec3(0.0));
      weight3 = clamp(overlap3.z / (overlap3.x + 1e-4 + overlap3.y + overlap3.z) * mix(0.5, height3.r, heightBand[2].w) * 2.0, 0.0, 1.0);
    #endif
  #endif

  vec3 color = combineLayer(albedo1, albedo2, weight2, 1);
  #if MAP_LAYERS == 3
    color = combineLayer(color, albedo3, weight3, 2);
  #endif
  float share2 = weight2 * (1.0 - weight3);
  float share1 = clamp(1.0 - share2 - weight3, 0.0, 1.0);
  #ifdef MAP_SURFACE_LAYERS
    surfaceWeights = vec3(share1, share2, weight3);
  #endif
  #ifdef SURFACE_CAPTURE_AO_0
    surfacePackedAo.x = SURFACE_CAPTURE_AO_0;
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

const WATER = `
uniform sampler2D wavesMap;
uniform vec4 waveOctave[4];   // scale, low to medium weight, share of the high weight
uniform vec2 waveOffset[4];
uniform int waveIterations;
uniform vec4 waveShape;       // high weight, sharpness, phase offset, normal strength
uniform vec4 waterColumn;     // depth, maximum depth, fog strength, decay strength
uniform vec3 waterBody;       // fog shadow strength, darkening, world units per Source unit
uniform vec2 waterRoughness;
uniform vec3 fogColor;
uniform vec3 decayColor;
uniform vec4 waterGlint;      // reflectance, fresnel exponent, specular power, debris reflectance
#ifdef MAP_WATER_DEBRIS
  uniform sampler2D debrisMap;
  uniform vec4 debrisShape;   // amount range, scale, edge sharpness
  uniform vec3 debrisTint;
#endif
varying vec3 vWorld;

vec4 shadeWater() {
  // Source horizontal plane.
  vec2 base = vec2(vWorld.x, -vWorld.z) * waterBody.z / 30.0;
  float rough = max(0.0, mix(waterRoughness.x, waterRoughness.y, vPaint.r));
  vec2 slope = vec2(0.0);
  vec2 phase = vec2(0.0);
  vec2 footprint = fwidth(base);
  for (int i = 0; i < 4; i++) {
    if (i >= waveIterations) break;
    vec2 scale = waveOctave[i].xy;
    float weight = mix(waveOctave[i].z, waveShape.x * rough, waveOctave[i].w);
    // Repeats under one pixel. The mip chain stops before the waves average
    // out, and a far sea would sparkle like static, so they are faded instead.
    vec2 repeats = footprint / scale;
    weight *= 1.0 - smoothstep(0.06, 0.4, max(repeats.x, repeats.y));
    vec2 wave = texture2D(wavesMap, waveOffset[i] + (base + phase) / scale).xy - 0.5;
    vec2 octave = wave * 2.0 * min(vec2(1.0), scale.yx / scale.xy) * (weight * 0.1);
    slope += octave;
    phase += octave * waveShape.y * scale * waveShape.z;
  }

  vec3 toCamera = cameraPosition - vWorld;
  vec3 view = normalize(toCamera);
  // A measured depth seen along the view ray stands in for the depth behind the pixel.
  float column = min(waterColumn.y, waterColumn.x / max(abs(view.y), 0.15) * 0.01);
  slope *= rough * 2.0 * waveShape.w * (1.0 + 8.0 * clamp(0.2 - column, 0.0, 1.0));

  vec3 flatNormal = mapNormal();
  vec4 light = mapLighting();
  float sunLit = light.a * max(dot(flatNormal, sunDirection), 0.0);
  vec3 total = light.rgb + sunColor * sunLit;
  // Source x, y to world x, -z.
  vec3 tilt = vec3(slope.x, 0.0, -slope.y);
  vec3 rippled = normalize(flatNormal + tilt * 3.0);

  vec3 decay = exp((decayColor - 1.0) * waterColumn.w * column);
  float fog = 1.0 - exp(-column * waterColumn.z);
  vec3 body = fogColor * mix(decay, vec3(1.0), clamp(waterColumn.z * 0.04, 0.0, 1.0));

  float edge = 0.0;
  float suppression = 0.0;
  float cover = 0.0;
  vec3 albedo = body * fog * waterBody.x;
  #ifdef MAP_WATER_DEBRIS
    float amount = clamp(mix(debrisShape.x, debrisShape.y, vPaint.b), 0.0, 1.0);
    vec4 debris = texture2D(debrisMap, base * 30.0 / debrisShape.z + phase * 0.01);
    edge = clamp((debris.a - (1.0 - amount)) * debrisShape.w, 0.0, 1.0);
    suppression = max(0.0, 1.0 - 2.0 * debris.a);
    cover = clamp(1.0 - suppression * 10.0, 0.0, 1.0) * edge;
    albedo = mix(albedo, debris.rgb * (cover * 0.5 + 0.5) * debrisTint, clamp(edge - suppression, 0.0, 1.0));
  #endif

  float open = clamp(1.0 - edge + suppression, 0.0, 1.0);
  float through = open * (1.0 - fog);
  float scatter = clamp(fog * open * (1.0 - waterBody.x), 0.0, 1.0);
  vec3 colour = mix(total * albedo * (1.0 - through), body * 4.0 * light.rgb, scatter);
  float behind = through * waterBody.y * dot(decay, vec3(0.2125, 0.7154, 0.0721)) * (1.0 - scatter);

  float reflectance = mix(waterGlint.x, waterGlint.w, cover);
  float fresnel = pow(max(1.0 - clamp(dot(view, rippled), 0.0, 1.0), 1e-9), waterGlint.y);
  float mirror = clamp((fresnel * (1.0 - reflectance) + reflectance) * (1.0 - edge * 0.75) * 1.5, 0.0, 1.0);

  float aligned = clamp(dot(sunDirection, reflect(-view, rippled)), 1e-4, 1.0);
  float exponent = mix(waterGlint.z, waterGlint.w * 8.0, edge) * mix(2.0, 0.2, clamp(rough, 0.0, 1.0));
  float glint = pow(aligned, exponent) * 0.1 + pow(aligned, exponent * 10.0);
  colour += sunColor * light.a * max(dot(rippled, sunDirection), 0.0) * glint * mix(1.0, waterGlint.w * 0.05, edge) * mirror;

  #ifdef MAP_WATER_REFLECTION
    vec3 reflected = sampleSky(reflect(-view, normalize(flatNormal + tilt * 6.0)));
  #else
    vec3 reflected = light.rgb;
  #endif
  colour = mix(colour, reflected, mirror);

  // The HDR target blends radiance. The direct canvas blends display-encoded values.
  float keep = clamp(behind * (1.0 - mirror), 0.0, 1.0);
  float transmission = mapOutputLinear ? keep : pow(keep, 1.0 / 2.2);
  return vec4(mapTonemap(colour / max(1.0 - keep, 1e-3)), 1.0 - transmission);
}
`;

export function fragmentPars(defines: Readonly<Record<string, unknown>>): string {
  const has = (name: string) => defines[name] !== undefined;
  return `
uniform sampler2D tintMask;
uniform float tintCoverage;
varying vec4 vTint;
varying vec3 vMapView;
#ifdef MAP_SURFACE_LAYERS
  vec3 surfaceWeights = vec3(1.0, 0.0, 0.0);
  vec3 surfacePackedAo;
#endif
#if defined(MAP_BLEND_HEIGHT) || defined(MAP_SURFACE_PROJECTED)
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
${TONEMAP}${LIGHT}${has('MAP_SMOKE_SHADOWS') ? SMOKE_SUN_SHADOWS : ''}${has('MAP_WATER_REFLECTION') ? SKY_CUBE : ''}`;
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
${WATER}
#endif
`;

export const FRAGMENT_ALBEDO = `
#if defined(MAP_BLEND_HEIGHT)
  diffuseColor *= blendHeightLayers();
#elif defined(MAP_BLEND_MASK)
  diffuseColor *= blendMaskedLayers();
#else
  #include <map_fragment>
  #ifdef SURFACE_CAPTURE_AO_0
    surfacePackedAo.x = SURFACE_CAPTURE_AO_0;
  #endif
#endif
`;

export const FRAGMENT_TINT = `
// A height blend has tinted each of its layers already.
#ifndef MAP_BLEND_HEIGHT
  #ifdef MAP_BLEND_MASK
    diffuseColor.rgb *= mix(vec3(1.0), vTint.rgb, texture2D(tintMask, vLayerUv01.xy).r);
  #else
    diffuseColor.rgb *= mix(vec3(1.0), vTint.rgb, texture2D(tintMask, vMapUv).r);
  #endif
#endif
diffuseColor.a *= mix(1.0, vTint.a, tintCoverage);
#ifdef MAP_DECAL
  vec4 decal = texture2D(decalMap, vDecalUv);
  diffuseColor.rgb = mix(mix(diffuseColor.rgb, decal.rgb, decal.a), diffuseColor.rgb * decal.rgb, decalMultiply);
#endif
`;

export const FRAGMENT_OUTPUT = `
#if defined(MAP_WATER)
  gl_FragColor = shadeWater();
#else
  #if defined(MAP_MODULATE)
    // Coverage fades the factor towards the value that leaves the pixel alone.
    outgoingLight = mix(vec3(MAP_MODULATE), outgoingLight, diffuseColor.a);
  #else
    #if defined(MAP_LIGHT_LIGHTMAP) || defined(MAP_LIGHT_VERTEX)
      vec4 light = mapLighting();
      vec3 normal = mapNormal();
      #ifdef MAP_SURFACE_LAYERS
        outgoingLight = shadeMappedSurface(outgoingLight, normal, light);
      #else
        float lambert = max(dot(normal, sunDirection), 0.0);
        float sunVisibility = light.a;
        #ifdef MAP_SMOKE_SHADOWS
          if (smokeShadowCount > 0 && lambert > 0.0 && sunVisibility > 0.001) sunVisibility *= smokeSunTransmission();
        #endif
        outgoingLight *= light.rgb + sunColor * lambert * sunVisibility;
      #endif
    #endif
    outgoingLight = mapTonemap(outgoingLight);
  #endif
  #include <opaque_fragment>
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
${TONEMAP}${SKY_CUBE}
varying vec3 vDirection;
void main() {
  gl_FragColor = vec4(mapTonemap(sampleSky(normalize(vDirection))), 1.0);
  #include <colorspace_fragment>
}
`;
