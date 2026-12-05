/**
 * Layer blends: a height blend of one to three layers with an optional colour
 * overlay and seam effects, two layers by a painted mask, and a decal on the
 * second coordinate set; and the projection along the world axes they and plain
 * surfaces may use. GLSL pieces for the hooks of mapSceneShaders, and their
 * defines and uniforms.
 */
import { Vector3, Vector4 } from 'three';

import type { MapBlend } from '../../data/vmsc/blends';
import { IDENTITY_AFFINE, type MapAffine } from '../../data/vmsc/fields';
import type { Defines, SurfacePass, Uniforms } from './mapSceneMaterials';

/** Declared once for both stages. */
export const BLEND_VARYINGS = `#ifdef MAP_LAYER_UVS
  // Affine rows of layers 1 to 3 and the overlay, or of the two layers and their mask.
  uniform vec3 layerRowU[4];
  uniform vec3 layerRowV[4];
  uniform float layerSet[4];
  varying vec4 vLayerUv01;
  varying vec4 vLayerUv23;
#endif
#ifdef MAP_BLEND_HEIGHT
  varying vec3 vVertexPaint;
#endif
#if defined(MAP_BIPLANAR) || defined(MAP_BLEND_EFFECTS) || defined(MAP_LIGHTS)
  varying vec3 vSourcePosition;
#endif
#ifdef MAP_DECAL
  varying vec2 vDecalUv;
#endif`;

export const BLEND_VERTEX_PARS = `#ifdef MAP_BLEND_HEIGHT
  attribute vec4 mapColor;
  uniform vec3 colorTint;
#endif
#if defined(MAP_BIPLANAR) || defined(MAP_BLEND_EFFECTS) || defined(MAP_LIGHTS)
  uniform vec3 gridOrigin;
  uniform vec3 gridStep;
#endif`;

/** After the second coordinate set: the decal and the layers may read it. */
export const BLEND_VERTEX = `#ifdef MAP_DECAL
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
#if defined(MAP_BIPLANAR) || defined(MAP_BLEND_EFFECTS) || defined(MAP_LIGHTS)
  vSourcePosition = mapPosition.xyz * gridStep + gridOrigin;
#endif`;

export const DECAL_PARS = `#ifdef MAP_DECAL
  uniform sampler2D decalMap;
  uniform float decalMultiply;
#endif`;

export const DECAL_TINT = `#ifdef MAP_DECAL
  vec4 decal = texture2D(decalMap, vDecalUv);
  diffuseColor.rgb = mix(mix(diffuseColor.rgb, decal.rgb, decal.a), diffuseColor.rgb * decal.rgb, decalMultiply);
#endif`;

/**
 * Projection along the world axes (VRF surface_height_layers.slang, planar_projection.slang): the plane the surface
 * faces most, cross-faded with the second one once the surface is more than about 35 degrees off its axis. The frame
 * is built once per fragment by the composite that reads it.
 */
export const BIPLANAR = `
struct Biplanar {
  vec2 majorUv;
  vec2 majorDx;
  vec2 majorDy;
  vec2 medianUv;
  vec2 medianDx;
  vec2 medianDy;
  vec2 weights;
};
Biplanar biplanar;

/* The two components a plane reads: a plane facing X reads yz, Y xz and Z xy. */
vec2 planeOf(vec3 value, int axis) {
  vec2 plane = value.xy;
  if (axis == 0) plane = value.yz;
  else if (axis == 1) plane = value.xz;
  return plane;
}

/* From the Source normal; positions in Source units scale by 1/64, mirrored as the game does. */
Biplanar biplanarFrame(vec3 normal) {
  vec3 scaled = vSourcePosition * (vec3(-1.0, 1.0, -1.0) / 64.0);
  vec3 dx = dFdx(scaled);
  vec3 dy = dFdy(scaled);
  vec3 facing = abs(normal);
  int major = facing.x > facing.y && facing.x > facing.z ? 0 : (facing.y > facing.z ? 1 : 2);
  int minor = facing.x < facing.y && facing.x < facing.z ? 0 : (facing.y < facing.z ? 1 : 2);
  int median = 3 - major - minor;
  float most = max(max(facing.x, facing.y), facing.z);
  float middle = facing.x + facing.y + facing.z - most - min(min(facing.x, facing.y), facing.z);
  vec2 weights = clamp((vec2(most, middle) - 0.5773) * 2.3657441, 0.0, 1.0);
  return Biplanar(
    planeOf(scaled, major), planeOf(dx, major), planeOf(dy, major),
    planeOf(scaled, median), planeOf(dx, median), planeOf(dy, median),
    weights / (weights.x + weights.y));
}

/* A texture laid out by the frame, scaled; the second plane is only read where it shows. */
vec4 sampleProjected(sampler2D map, vec2 scale) {
  vec4 texel = textureGrad(map, biplanar.majorUv * scale, biplanar.majorDx * scale, biplanar.majorDy * scale) * biplanar.weights.x;
  if (biplanar.weights.y > 0.0) {
    texel += textureGrad(map, biplanar.medianUv * scale, biplanar.medianDx * scale, biplanar.medianDy * scale) * biplanar.weights.y;
  }
  return texel;
}
`;

/** An unblended colour texture projected along the world axes (`g_nUVSet1` 0 of the environment shaders). */
export const PROJECTED = `
uniform vec2 projectedScale;

vec4 projectedColor() {
  biplanar = biplanarFrame(sourceVector(mapNormal()));
  return sampleProjected(map, projectedScale);
}
`;

export const HEIGHT_BLEND = `
uniform sampler2D layerHeight1;
#if MAP_LAYERS > 1
  uniform sampler2D layerColor2;
  uniform sampler2D layerHeight2;
#endif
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
uniform vec4 heightBand[3];   // scale, zero point, softness, mask with height
uniform vec4 layerMix[3];     // underlying influence, colour overlay, colour replace, model tint
uniform vec3 layerMask[3];    // tint mask contrast and brightness, vertex colour mode
uniform vec2 heightLod[3];    // levels the shipped height texture lies below the game's, the game's last level
uniform vec4 correctRows[9];
uniform vec4 tintedRows[9];
uniform vec4 facing[2];       // direction of layers 2 and 3, and whether it applies
uniform vec2 facingRange[2];  // spread and softness
uniform float modelTintAmount;
uniform float softnessAtRange;
#ifdef MAP_BLEND_EFFECTS
  // Of layers 2 and 3.
  uniform vec4 seamBorder[2];  // spread, softness, offset, mode: 0 multiply, 1 replace, 2 mod2x, 3 colorize
  uniform vec4 seamTint[2];    // linear tint, and whether only inside the tint mask
  uniform vec4 seamAmount[2];  // border on the lower and upper side, bevel on the lower and upper side
  uniform vec4 seamBevel[2];   // spread, softness, offset, strength
  uniform float seamCurve[2];
  uniform vec2 normalReplace;  // of layers 2 and 3: how far their flat normal replaces the bevels below
  // The world normal the bevels leave, for the sun term.
  vec3 seamNormal;
#endif

/* A mesh coordinate set, or for set 0 the projection, scaled by the layer's transform. */
vec4 sampleLayer(sampler2D map, int layer, vec2 meshUv) {
  #ifdef MAP_BIPLANAR
    // One return: Direct3D's compiler warns about an early one.
    vec4 texel;
    if (layerSet[layer] < 0.5) texel = sampleProjected(map, vec2(layerRowU[layer].x, layerRowV[layer].y));
    else texel = texture2D(map, meshUv);
    return texel;
  #else
    return texture2D(map, meshUv);
  #endif
}

/* VRF ColorizeTint: the colour's luminance in the tint's hue, never brighter than a dark tint allows. */
vec3 colorizeTint(vec3 color, vec3 tint, float amount) {
  vec3 hue = normalize(max(tint, vec3(0.001)));
  float luma = dot(color, LUMA);
  float level = min(luma / dot(hue, LUMA), 3.0 * luma * max(max(tint.r, tint.g), tint.b));
  return clamp(mix(color, hue * level, amount), 0.0, 1.0);
}

/* Colour correction, the texture tint inside the tint mask, then the instance tint. */
vec3 layerAlbedo(vec3 color, float tintMask, int layer) {
  vec4 c = vec4(color, 1.0);
  int row = layer * 3;
  vec3 corrected = vec3(dot(correctRows[row], c), dot(correctRows[row + 1], c), dot(correctRows[row + 2], c));
  vec3 tinted = vec3(dot(tintedRows[row], c), dot(tintedRows[row + 1], c), dot(tintedRows[row + 2], c));
  vec3 instance = vTint.rgb;
  float amount = modelTintAmount * (1.0 - min(min(instance.r, instance.g), instance.b)) * tintMask * layerMix[layer].w;
  return colorizeTint(mix(corrected, tinted, tintMask), instance, amount);
}

float tintMaskOf(float height, int layer) {
  return clamp(((height - 0.5) * layerMask[layer].x + 0.5) * layerMask[layer].y, 0.0, 1.0);
}

#if MAP_LAYERS > 1
float facingMask(int index, vec3 normal) {
  if (facing[index].w < 0.5) return 1.0;
  float towards = dot(facing[index].xyz, normal);
  return clamp(((towards - 1.0) + facingRange[index].x * 2.0) / (max(facingRange[index].y, 1e-4) * 2.0) + 0.5, 0.0, 1.0);
}

/*
 * VRF BlendSoftnessAtRange: the seam softens with the mip level of the height texture, counted in levels of the
 * game's full texture, and with how fast the height changes on screen. WebGL 2 has no textureQueryLod; this is the
 * isotropic level of the same coordinates, clamped to the levels the texture has as textureQueryLod's x is.
 */
float softnessAt(sampler2D heights, vec2 uv, float height, int layer, float share) {
  vec2 size = vec2(textureSize(heights, 0));
  vec2 dx = dFdx(uv) * size;
  vec2 dy = dFdy(uv) * size;
  float lod = clamp(0.5 * log2(max(max(dot(dx, dx), dot(dy, dy)), 1e-8)) + heightLod[layer].x, 0.0, heightLod[layer].y);
  return lod * lod * (0.0125 + fwidth(height * heightBand[layer].x)) * 0.02 * softnessAtRange * share;
}

/* The share of a layer's weight that reaches the composite. */
float composite(float weight) {
  return weight > 0.05 ? weight : 0.0;
}

vec3 combineLayer(vec3 color, vec3 upper, float weight, int layer) {
  float amount = composite(weight);
  if (layerMix[layer].y > 0.0) {
    color *= mix(vec3(1.0), sRGBTransferOETF(vec4(clamp(upper, 0.0, 1.0), 1.0)).rgb * 2.0, amount * layerMix[layer].y);
  }
  return mix(color, upper, amount * layerMix[layer].z);
}
#endif

#ifdef MAP_NEW_BLENDING
float bandWeight(float difference, float paint, float rawHeight, float softness, float maskWithHeight) {
  softness = max(softness, 1e-4);
  float quarter = softness * 0.25;
  float edge = 0.02 + quarter;
  float crossfade = clamp(0.5 + difference / (2.0 * softness), 0.0, 1.0);
  float high = clamp((clamp(paint + difference * 0.1 + 0.2, 0.0, 1.0) - (0.98 - quarter)) / edge, 0.0, 1.0);
  crossfade = mix(crossfade, 1.0, high);
  float low = clamp((edge - clamp(paint + difference * 0.05 - 0.05, 0.0, 1.0)) / edge, 0.0, 1.0);
  crossfade = mix(crossfade, 0.0, low);
  return clamp(crossfade * mix(0.5, rawHeight, maskWithHeight) * 2.0, 0.0, 1.0);
}

/* What the layers below hand up: their signed paint, its weighted share and their height; and the difference the
   weight came from, zero on the seam. */
struct Carry {
  float weight;
  float difference;
  float signedRaw;
  float signedCarry;
  float underHeight;
};

Carry blendBand(Carry below, float paint, float rawHeight, int layer, float softness) {
  Carry result = Carry(0.0, 0.0, 0.0, 0.0, below.underHeight);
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
#elif MAP_LAYERS > 1
/* Overlapping height bands (VRF GetOldBlend): the lower layers' band and the upper layer's, placed by the paint.
   Each zero point rises by half the range softness its band carries. */
struct OldBlend {
  float weight;
  float below;        // the lower layers' height above their zero point
  float belowScale;   // their height scale plus the softness
  float belowOffset;  // where the paint puts them
  float belowZero;    // layer 1's shifted zero point
  float belowHeight;  // their height in the shared range
  float aboveDelta;   // the upper layer's height above its zero point
  float aboveScale;   // its height scale less the softness
  float aboveOffset;  // where the paint puts it
  float aboveZero;
  float softness;
  float maskHeight;   // its height folded in by mask with height
};

float scaleLess(float scale, float softness) {
  float difference = scale - softness;
  return difference == 0.0 ? 1e-4 : difference;
}

float paintedOffset(float belowZero, float belowScale, float aboveZero, float aboveScale, float softness, float paint) {
  return mix(-belowZero * belowScale - (1.0 - aboveZero) * aboveScale - softness, (1.0 - belowZero) * belowScale + aboveZero * aboveScale, paint);
}

OldBlend oldBlend2(vec2 rawHeight, float paint, float softnessBelow, float softness, vec2 zeroShift) {
  vec2 zero = vec2(heightBand[0].y, heightBand[1].y) + zeroShift;
  float scaleBelow = heightBand[0].x + softnessBelow;
  float span = scaleLess(heightBand[1].x, softness);
  float below = (rawHeight.x - zero.x) * scaleBelow;
  float offset = paintedOffset(zero.x, scaleBelow, zero.y, heightBand[1].x + softness, softness, paint);
  float above = (rawHeight.y - zero.y) * span + offset;
  vec2 overlap = max(vec2(below, above) - max(below, above) + softness, vec2(0.0));
  float maskHeight = mix(0.5, rawHeight.y, heightBand[1].w);
  return OldBlend(clamp(overlap.y / (overlap.x + 1e-4 + overlap.y) * maskHeight * 2.0, 0.0, 1.0),
    rawHeight.x - zero.x, scaleBelow, 0.0, zero.x, below, rawHeight.y - zero.y, span, offset, zero.y, softness, maskHeight);
}

/* Layer 3 shares layer 1's range with layer 2; its seam sees layers 1 and 2 as one, mixed by layer 2's weight. */
OldBlend oldBlend3(OldBlend lower, float rawHeight, float paint, float softness, float zeroShift) {
  float zero = heightBand[2].y + zeroShift;
  float span = scaleLess(heightBand[2].x, softness);
  float offset = paintedOffset(lower.belowZero, lower.belowScale, zero, heightBand[2].x + softness, softness, paint);
  float above = (rawHeight - zero) * span + offset;
  float second = lower.aboveDelta * lower.aboveScale;
  float heightLower = lower.weight > 0.05 ? mix(lower.belowHeight, second, lower.weight) : lower.belowHeight;
  vec3 overlap = max(vec3(lower.belowHeight, second + lower.aboveOffset, above) - max(heightLower, above) + softness, vec3(0.0));
  float maskHeight = mix(0.5, rawHeight, heightBand[2].w);
  return OldBlend(clamp(overlap.z / (overlap.x + 1e-4 + overlap.y + overlap.z) * maskHeight * 2.0, 0.0, 1.0),
    mix(lower.below, lower.aboveDelta, lower.weight), mix(lower.belowScale, lower.aboveScale, lower.weight),
    lower.weight > 0.05 ? lower.aboveOffset * lower.weight : 0.0, lower.belowZero, heightLower,
    rawHeight - zero, span, offset, zero, softness, maskHeight);
}
#endif

#ifdef MAP_BLEND_EFFECTS
/* 1 across the middle of a paint gradient, falling to 0 over the outer 1/k of each end. */
float paintTransition(float paint, float k) {
  return clamp(paint * k, 0.0, 1.0) * clamp((1.0 - paint) * k, 0.0, 1.0);
}

/* A plateau of width spread around the seam, fading out over softness, less where the softness dwarfs the spread. */
float seamBand(float difference, float spread, float softness, float authoredSpread) {
  return (1.0 - smoothstep(spread - softness, spread + softness, abs(difference)))
    * (1.0 - clamp(softness / authoredSpread * 0.01, 0.0, 1.0));
}

/* VRF ApplyBorderSides: recolours each side by its amount. */
void borderSides(inout vec3 lower, inout vec3 upper, vec2 amounts, float tintMask, int index) {
  vec3 tint = seamTint[index].rgb;
  float mode = seamBorder[index].w;
  float mask = seamTint[index].w > 0.5 ? tintMask : 1.0;
  vec2 weights = amounts * mask;
  if (mode > 2.5) {
    lower = mix(lower, colorizeTint(lower, tint, mask), amounts.x);
    upper = mix(upper, colorizeTint(upper, tint, mask), amounts.y);
  } else if (mode > 0.5 && mode < 1.5) {
    lower = mix(lower, tint, weights.x);
    upper = mix(upper, tint, weights.y);
  } else {
    vec3 factor = mode > 1.5 ? tint * 2.0 : tint;
    lower *= mix(vec3(1.0), factor, weights.x);
    upper *= mix(vec3(1.0), factor, weights.y);
  }
}

/* The screen-space normal of the surface pushed out by a ramp, oriented as mapNormal. */
vec3 rampSlope(vec3 offset) {
  vec3 ramped = vSourcePosition + offset;
  return cross(dFdx(ramped), dFdy(ramped));
}

/* VRF FoldBevelNormal with flat layer normals: the normal tilted towards the slope, folded into what the seams below
   left. In world space, as the tangent frame around the vertex normal (the face normal on unlit batches) is
   orthonormal. */
vec3 foldBevel(vec3 normal, vec3 geometric, vec3 slope, float amount) {
  vec3 bevel = normalize(mix(geometric, normalize(slope), amount));
  return normalize(normal + bevel - geometric);
}
#endif

#if defined(MAP_BLEND_EFFECTS) && defined(MAP_NEW_BLENDING)
/* Where a layer meets everything under it: its border and bevel are bands around difference 0. */
struct Seam {
  float difference;
  float paintMask;    // 0 where the paint is flat, 1 across a transition
  float heightScale;  // seam width, from the height scales of the layers it joins
  float softness;
  float weight;
  float maskHeight;
  float tintMask;     // of everything up to this layer
};

Seam seamOf(Carry carry, float paint, float heightScale, float softness, float rawHeight, int layer, float tintMask) {
  return Seam(carry.difference, paintTransition(paint, 5.0), 0.5 + 0.5 * heightScale, softness, carry.weight,
    mix(0.5, rawHeight, heightBand[layer].w), tintMask);
}

void blendBorder(inout vec3 lower, inout vec3 upper, Seam seam, int index) {
  vec4 border = seamBorder[index];
  if (border.x > 0.0) {
    float spread = border.x * seam.heightScale * seam.paintMask;
    float softness = seam.softness + border.y;
    vec2 sides = clamp(seamAmount[index].xy * seam.maskHeight * 2.0, 0.0, 1.0);
    float amount = seamBand(seam.difference + border.z, spread, softness, border.x)
      * clamp(seam.paintMask * mix(4.0, 1.0, clamp(softness * 0.5, 0.0, 1.0)), 0.0, 1.0)
      * mix(sides.x, sides.y, seam.weight);
    borderSides(lower, upper, vec2(amount), seam.tintMask, index);
  }
}

vec3 bevelSeam(vec3 normal, vec3 geometric, Seam seam, int index) {
  vec4 bevel = seamBevel[index];
  float curve = seamCurve[index];
  float spread = bevel.x * seam.heightScale * seam.paintMask;
  float softness = (seam.softness + bevel.y) * seam.paintMask;
  float difference = seam.difference + bevel.z;
  float ramp = clamp(difference / max(spread + softness, 1e-5) * 0.5 + 0.5, 0.0, 1.0);
  float power = 1.0 + curve * curve * 10.0;
  vec3 slope = rampSlope(geometric * (curve > 0.0 ? pow(ramp, power) : 1.0 - pow(1.0 - ramp, power)));
  float amount = seamBand(difference, spread, softness, bevel.x) * mix(seamAmount[index].z, seamAmount[index].w, seam.weight) * bevel.w;
  bool level = bevel.x == 0.0 || bevel.w == 0.0 || seam.paintMask == 0.0 || dot(slope, slope) <= 0.0;
  return level ? normal : foldBevel(normal, geometric, slope, amount);
}
#elif defined(MAP_BLEND_EFFECTS)
/* VRF GetOldBorderAmount: how far the upper band, grown by the spread, overlaps the lower ones, times the reverse. */
float oldBorderAmount(OldBlend blend, float paint, int index) {
  vec4 border = seamBorder[index];
  float paintMask = paintTransition(paint, 10.0);
  float below = blend.below * (blend.belowScale + border.y) + blend.belowOffset;
  float above = blend.aboveDelta * (blend.aboveScale - border.y) + blend.aboveOffset - border.y;
  float aboveGrown = above + (border.x + border.z) * paintMask;
  float belowGrown = below + (border.x - border.z) * paintMask;
  float shift = blend.softness + border.y;
  vec2 aboveOverlap = max(vec2(0.0), vec2(below, aboveGrown) - (max(below, aboveGrown) - shift));
  vec2 belowOverlap = max(vec2(0.0), vec2(belowGrown, above) - (max(belowGrown, above) - shift));
  float aboveShare = aboveOverlap.y / (aboveOverlap.x + 0.001 + aboveOverlap.y);
  float belowBiased = belowOverlap.x + 0.001;
  return aboveShare * belowBiased / (belowBiased + belowOverlap.y);
}

void oldBorder(inout vec3 lower, inout vec3 upper, OldBlend blend, float paint, float tintMask, int index) {
  vec2 sides = clamp(seamAmount[index].xy * blend.maskHeight * 2.0, 0.0, 1.0);
  borderSides(lower, upper, oldBorderAmount(blend, paint, index) * sides, tintMask, index);
}

/* VRF BlendBevelNormalOld: a ramp that rises over the lower half of the bands' overlap and falls over the upper. */
vec3 bevelOld(vec3 normal, vec3 geometric, OldBlend blend, float paint, int index) {
  vec4 bevel = seamBevel[index];
  float below = blend.below * (blend.belowScale + bevel.y) + blend.belowOffset;
  float above = blend.aboveDelta * (blend.aboveScale - bevel.y) + blend.aboveOffset + bevel.x;
  vec2 overlap = max(vec2(0.0), vec2(below, above) - (max(below, above) - (blend.softness + bevel.y)));
  float share = overlap.y / (overlap.x + 0.001 + overlap.y);
  float curve = max(0.2, seamCurve[index] * 2.0);
  float rise = pow(smoothstep(0.0, 0.5, share), curve);
  float fall = pow(1.0 - smoothstep(0.5, 1.0, share), curve);
  vec3 slope = rampSlope(geometric * ((rise + 1.0 - fall) * bevel.w));
  float amount = rise * fall * smoothstep(0.0, max(bevel.y, 1e-4), paint) * paintTransition(paint, 10.0)
    * mix(1.0, seamAmount[index].z, blend.weight) * mix(seamAmount[index].w, 1.0, blend.weight);
  bool level = bevel.w == 0.0 || (seamAmount[index].z == 0.0 && seamAmount[index].w == 0.0) || dot(slope, slope) <= 0.0;
  return level ? normal : foldBevel(normal, geometric, slope, amount);
}

/* Only where the upper layer stands above the lower ones does its flat normal replace theirs. */
float oldNormalGate(OldBlend blend) {
  return clamp(blend.aboveDelta * blend.aboveScale + blend.aboveOffset + blend.aboveZero - blend.belowHeight, 0.0, 1.0);
}
#endif

#ifdef MAP_OVERLAY
float overlayAmount(float tintMask, float maskStrength, float layerStrength, float share) {
  float mask = maskStrength > 0.0 ? tintMask : 1.0 - tintMask;
  return mix(1.0, mask, abs(maskStrength)) * layerStrength * share;
}
#endif

/* The composited albedo, and layer 1's coverage. */
vec4 blendHeightLayers() {
  vec3 normal = sourceVector(mapNormal());
  #ifdef MAP_BIPLANAR
    biplanar = biplanarFrame(normal);
  #endif

  vec4 color1 = sampleLayer(map, 0, vLayerUv01.xy);
  vec4 height1 = sampleLayer(layerHeight1, 0, vLayerUv01.xy);
  float tintMask1 = tintMaskOf(height1.g, 0);
  vec3 albedo1 = layerAlbedo(color1.rgb, tintMask1, 0);
  #if MAP_LAYERS == 1
    // csgo_environment: the vertex colour applies inside the raw tint mask.
    return vec4(albedo1 * mix(vec3(1.0), vVertexPaint, height1.g), color1.a);
  #else
    vec4 color2 = sampleLayer(layerColor2, 1, vLayerUv01.zw);
    vec4 height2 = sampleLayer(layerHeight2, 1, vLayerUv01.zw);
    float tintMask2 = tintMaskOf(height2.g, 1);
    vec3 albedo2 = layerAlbedo(color2.rgb, tintMask2, 1);
    #if MAP_LAYERS == 3
      vec4 color3 = sampleLayer(layerColor3, 2, vLayerUv23.xy);
      vec4 height3 = sampleLayer(layerHeight3, 2, vLayerUv23.xy);
      float tintMask3 = tintMaskOf(height3.g, 2);
      vec3 albedo3 = layerAlbedo(color3.rgb, tintMask3, 2);
    #else
      float tintMask3 = 0.0;
    #endif

    float paint2 = clamp(vPaint.x * 1.1 - 0.05, 0.0, 1.0);
    float paint3 = clamp(vPaint.y * 1.1 - 0.05, 0.0, 1.0);
    // Each layer softens at range by its share of the paint, taken before the facing masks.
    vec3 shares = normalize(vec3(clamp(1.0 - paint2 - paint3, 0.0, 1.0), paint2, paint3));
    float range1 = softnessAt(layerHeight1, vLayerUv01.xy, height1.r, 0, shares.x);
    float range2 = softnessAt(layerHeight2, vLayerUv01.zw, height2.r, 1, shares.y);
    paint2 *= facingMask(0, normal);
    float paintSoftness2 = max(min(vPaint.w + heightBand[1].z, 1.0), 1e-4);
    // Layer 1's term lands twice, as in the game.
    float softness2 = paintSoftness2 + range1 * 2.0 + range2;
    #if MAP_LAYERS == 3
      paint3 *= facingMask(1, normal);
      float range3 = softnessAt(layerHeight3, vLayerUv23.xy, height3.r, 2, shares.z);
      float softness3 = max(min(vPaint.w + heightBand[2].z, 1.0), 1e-4) + range1 + range2 + range3;
    #endif
    float weight2;
    float weight3 = 0.0;
    vec3 color = albedo1;
    #ifdef MAP_BLEND_EFFECTS
      // Seams take the tint mask of everything composited below them.
      vec3 bent = normal;
      float tintMaskBelow;
    #endif

    #ifdef MAP_NEW_BLENDING
      Carry base = Carry(0.0, 0.0, 0.0, 0.0, (height1.r - heightBand[0].y) * heightBand[0].x);
      Carry second = blendBand(base, paint2, height2.r, 1, softness2);
      weight2 = second.weight;
      #ifdef MAP_BLEND_EFFECTS
        tintMaskBelow = mix(tintMask1, tintMask2, weight2);
        Seam seam2 = seamOf(second, paint2, max(abs(heightBand[0].x), abs(heightBand[1].x)), softness2, height2.r, 1, tintMaskBelow);
        blendBorder(color, albedo2, seam2, 0);
        bent = bevelSeam(bent, normal, seam2, 0);
        // The flat normal of the layer replaces the bevel where the layer lies.
        bent = mix(bent, normal, composite(weight2) * normalReplace.x);
      #endif
      color = combineLayer(color, albedo2, weight2, 1);
      #if MAP_LAYERS == 3
        Carry third = blendBand(second, paint3, height3.r, 2, softness3);
        weight3 = third.weight;
        #ifdef MAP_BLEND_EFFECTS
          Seam seam3 = seamOf(third, paint3, max(abs(mix(heightBand[0].x, heightBand[1].x, weight2)), abs(heightBand[2].x)),
            softness3, height3.r, 2, mix(tintMaskBelow, tintMask3, weight3));
          blendBorder(color, albedo3, seam3, 1);
          bent = mix(bevelSeam(bent, normal, seam3, 1), normal, composite(weight3) * normalReplace.y);
        #endif
        color = combineLayer(color, albedo3, weight3, 2);
      #endif
    #else
      OldBlend second = oldBlend2(vec2(height1.r, height2.r), paint2, paintSoftness2 + range1, softness2,
        vec2(range1, range1 + range2) * 0.5);
      weight2 = second.weight;
      #ifdef MAP_BLEND_EFFECTS
        tintMaskBelow = mix(tintMask1, tintMask2, weight2);
        oldBorder(color, albedo2, second, paint2, tintMaskBelow, 0);
        bent = bevelOld(bent, normal, second, paint2, 0);
        // The flat normal of the layer replaces the bevel where it stands above.
        bent = mix(bent, normal, composite(weight2) * normalReplace.x * oldNormalGate(second));
      #endif
      color = combineLayer(color, albedo2, weight2, 1);
      #if MAP_LAYERS == 3
        OldBlend third = oldBlend3(second, height3.r, paint3, softness3, (range1 + range2 + range3) * 0.5);
        weight3 = third.weight;
        #ifdef MAP_BLEND_EFFECTS
          oldBorder(color, albedo3, third, paint3, mix(tintMaskBelow, tintMask3, weight3), 1);
          bent = mix(bevelOld(bent, normal, third, paint3, 1), normal, composite(weight3) * normalReplace.y * oldNormalGate(third));
        #endif
        color = combineLayer(color, albedo3, weight3, 2);
      #endif
    #endif
    #ifdef MAP_BLEND_EFFECTS
      seamNormal = normalize(vec3(bent.x, bent.z, -bent.y));
    #endif

    float share2 = weight2 * (1.0 - weight3);
    float share1 = clamp(1.0 - share2 - weight3, 0.0, 1.0);

    #ifdef MAP_OVERLAY
      float amount = overlayAmount(tintMask1, overlayMaskStrength.x, overlayLayerStrength.x, share1)
        + overlayAmount(tintMask2, overlayMaskStrength.y, overlayLayerStrength.y, share2);
      #if MAP_LAYERS == 3
        amount += overlayAmount(tintMask3, overlayMaskStrength.z, overlayLayerStrength.z, weight3);
      #endif
      vec3 overlay = sampleLayer(overlayMap, 3, vLayerUv23.zw).rgb * 2.0 - 1.0;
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

export const MASK_BLEND = `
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
  vec3 first = color1.rgb * tint1;
  vec3 second = texture2D(layerColor2, vLayerUv01.zw).rgb * tint2;
  #ifdef MAP_LAYER_TINTS
    // F_ENABLE_TINT_MASKS: red tints layer 1 and green layer 2, each before the blend.
    vec2 layerTints = texture2D(tintMask, vLayerUv01.xy).rg;
    first *= mix(vec3(1.0), vTint.rgb, layerTints.r);
    second *= mix(vec3(1.0), vTint.rgb, layerTints.g);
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
  return vec4(mix(first, second, factor), color1.a);
}
`;

const IDENTITY_ROWS = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0];

/** Two vec3 rows per affine transform, four transforms. */
function affineUniforms(affines: readonly (MapAffine | undefined)[], sets: readonly number[]): Uniforms {
  const rowU = new Float32Array(12);
  const rowV = new Float32Array(12);
  for (let index = 0; index < 4; index += 1) {
    const [a, b, tx, c, d, ty] = affines[index] ?? IDENTITY_AFFINE;
    rowU.set([a, b, tx], index * 3);
    rowV.set([c, d, ty], index * 3);
  }
  return {
    layerRowU: { value: rowU },
    layerRowV: { value: rowV },
    // An array: Direct3D emulates a dynamic index into a vector, slowly.
    layerSet: { value: new Float32Array(Array.from({ length: 4 }, (_, index) => sets[index] ?? 1)) },
  };
}

type HeightBlend = Extract<MapBlend, { kind: 'height' }>;
type Layer = HeightBlend['layers'][number];

const BORDER_MODES = { multiply: 0, replace: 1, mod2x: 2, colorize: 3 } as const;

/** Of layers 2 and 3; a layer without effects has none of either, but still replaces the bevels below it. */
function seamUniforms(layers: readonly (Layer | undefined)[]): Uniforms {
  const upper = [layers[1]?.effects ?? null, layers[2]?.effects ?? null];
  const each = (values: (effects: NonNullable<Layer['effects']>) => readonly number[], none: readonly number[]) =>
    new Float32Array(upper.flatMap((effects) => effects === null ? none : values(effects)));
  return {
    seamBorder: { value: each(({ border }) => [border.spread, border.softness, border.offset, BORDER_MODES[border.mode]], [0, 0, 0, 0]) },
    seamTint: { value: each(({ border }) => [...border.tint, border.tintMask ? 1 : 0], [1, 1, 1, 0]) },
    seamAmount: { value: each(({ border, bevel }) => [...border.layerAmount, ...bevel.layerAmount], [0, 0, 0, 0]) },
    seamBevel: { value: each(({ bevel }) => [bevel.spread, bevel.softness, bevel.offset, bevel.strength], [0, 0, 0, 0]) },
    seamCurve: { value: each(({ bevel }) => [bevel.curve], [0]) },
    normalReplace: { value: [layers[1]?.normalReplace ?? 1, layers[2]?.normalReplace ?? 1] },
  };
}

function heightUniforms(blend: HeightBlend, pass: SurfacePass): Uniforms {
  const { overlay } = blend;
  const layers: readonly (Layer | undefined)[] = blend.layers;
  const each = (values: (layer: Layer, index: number) => readonly number[], none: readonly number[]) =>
    new Float32Array(Array.from({ length: 3 }, (_, index) => layers[index] === undefined ? none : values(layers[index], index)).flat());
  const perLayer = (values: (layer: Layer) => readonly number[]) => each(values, [0, 0, 0, 0]);
  const rows = (matrix: (layer: Layer) => readonly number[]) => each(matrix, IDENTITY_ROWS);
  const facings = [layers[1]?.facing ?? null, layers[2]?.facing ?? null];
  const heights = blend.layers.map((layer) => pass.texture(layer.height, false));
  return {
    ...affineUniforms(
      [layers[0]?.uv, layers[1]?.uv, layers[2]?.uv, overlay?.uv],
      [layers[0]?.uvSet ?? 1, layers[1]?.uvSet ?? 1, layers[2]?.uvSet ?? 1, overlay?.uvSet ?? 1],
    ),
    layerHeight1: { value: heights[0] },
    ...(layers[1] === undefined ? {} : {
      layerColor2: { value: pass.texture(layers[1].texture, true) },
      layerHeight2: { value: heights[1] },
    }),
    ...(layers[2] === undefined ? {} : {
      layerColor3: { value: pass.texture(layers[2].texture, true) },
      layerHeight3: { value: heights[2] },
    }),
    ...(overlay === null ? {} : {
      overlayMap: { value: pass.texture(overlay.texture, true) },
      overlayLayerStrength: { value: overlay.layerStrength },
      overlayMaskStrength: { value: overlay.maskStrength },
      overlayContrast: { value: [overlay.darkness, overlay.brightness] },
    }),
    heightBand: { value: perLayer((layer) => [layer.heightScale, layer.heightZero, layer.softness, layer.maskWithHeight]) },
    layerMix: { value: perLayer((layer) => [layer.underlying, layer.colorOverlay, layer.colorReplace, layer.modelTint ? 1 : 0]) },
    layerMask: { value: each((layer) => [layer.tintMask[0], layer.tintMask[1], layer.vertexColorMode], [0, 0, 0]) },
    // The shipped chain runs down to the game's last level.
    heightLod: { value: each((layer, index) => [layer.heightLodBias, layer.heightLodBias + heights[index]!.mipmaps.length - 1], [0, 0]) },
    correctRows: { value: rows((layer) => layer.correct ?? IDENTITY_ROWS) },
    tintedRows: { value: rows((layer) => layer.tinted) },
    // A direction without height gets a little, so that it can be normalised.
    facing: { value: new Float32Array(facings.flatMap((facing) => {
      if (facing === null) return [0, 0, 1, 0];
      const [x, y, z] = facing.direction;
      return [...new Vector3(x, y, z === 0 ? 0.0001 : z).normalize().toArray(), 1];
    })) },
    facingRange: { value: new Float32Array(facings.flatMap((facing) => [facing?.spread ?? 0, facing?.softness ?? 1])) },
    modelTintAmount: { value: blend.modelTintAmount },
    softnessAtRange: { value: blend.softnessAtRange },
    colorTint: { value: blend.colorTint },
    ...seamUniforms(layers),
  };
}

function maskUniforms(blend: Extract<MapBlend, { kind: 'mask' }>, pass: SurfacePass): Uniforms {
  const { mask } = blend;
  return {
    ...affineUniforms([blend.layer1Uv, blend.layer2Uv, mask?.uv], []),
    layerColor2: { value: pass.texture(blend.layer2, true) },
    tint1: { value: blend.tint1 },
    tint2: { value: blend.tint2 },
    ...(mask === null ? {} : {
      blendMask: { value: pass.texture(mask.texture, false) },
      maskChannel: { value: new Vector4(mask.channel === 'r' ? 1 : 0, mask.channel === 'g' ? 1 : 0, 0, mask.channel === 'a' ? 1 : 0) },
      maskSoftness: { value: mask.softness.source === 'constant' ? [mask.softness.value, 0, 0]
        : mask.softness.source === 'maskRed' ? [0, 1, 0] : [0, 0, 1] },
      border: { value: mask.border === null ? [0, 1, 0] : [mask.border.offset, mask.border.softness, mask.border.strength] },
      borderTint: { value: mask.border?.tint ?? [1, 1, 1] },
    }),
  };
}

/**
 * In this order, which Three keys programs by. `layerUvs`: the layers transform
 * the base coordinates themselves (surfaceStreams).
 */
export function blendDefines(blend: MapBlend | null, layerUvs: boolean): Defines {
  const defines: Defines = {};
  if (blend?.kind === 'height') {
    defines['MAP_BLEND_HEIGHT'] = '';
    defines['MAP_LAYERS'] = blend.layers.length;
    if (blend.newBlending) defines['MAP_NEW_BLENDING'] = '';
    if (blend.overlay !== null) defines['MAP_OVERLAY'] = '';
    if (blend.layers.some((layer) => layer.uvSet === 0) || blend.overlay?.uvSet === 0) defines['MAP_BIPLANAR'] = '';
    if (blend.layers.some((layer) => layer.effects !== null)) defines['MAP_BLEND_EFFECTS'] = '';
  }
  if (blend?.kind === 'mask') {
    defines['MAP_BLEND_MASK'] = '';
    if (blend.mask !== null) defines['MAP_MASK_TEXTURE'] = '';
  }
  if (layerUvs) defines['MAP_LAYER_UVS'] = '';
  if (blend?.kind === 'decal') defines['MAP_DECAL'] = '';
  return defines;
}

export function blendUniforms(blend: MapBlend | null, pass: SurfacePass): Uniforms {
  if (blend?.kind === 'height') return heightUniforms(blend, pass);
  if (blend?.kind === 'mask') return maskUniforms(blend, pass);
  if (blend?.kind === 'decal') {
    return {
      decalMap: { value: pass.texture(blend.texture, true) },
      decalMultiply: { value: blend.multiply ? 1 : 0 },
    };
  }
  return {};
}
