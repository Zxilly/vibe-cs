/**
 * GLSL of the map scene. One source for every surface, selected by defines (which
 * Three makes part of the program key), patched into MeshBasicMaterial so that
 * clipping and blending stay Three's; alpha testing is CS2's coverage rule
 * (FRAGMENT_ALPHA_TEST). Surfaces and the sky write linear light, and blend, in
 * a half-float target; one post pass tonemaps it.
 *
 * Layer blends, water and fog follow ValveResourceFormat's shaders (MIT, see
 * public/licenses), without normal, roughness or occlusion maps. Fog goes on
 * each surface's linear light before it blends.
 *
 * Each feature keeps its GLSL in its own module; the hooks below put the
 * pieces where Three's include points and their declarations require them.
 */
import type { WebGLProgramParametersWithUniforms } from 'three';

import {
  BIPLANAR, BLEND_VARYINGS, BLEND_VERTEX, BLEND_VERTEX_PARS, DECAL_PARS, DECAL_TINT, HEIGHT_BLEND, MASK_BLEND, PROJECTED,
} from './mapSceneLayerBlends';
import { FOG } from './mapSceneFog';
import { LIGHT_PARS, LIGHT_VARYINGS, LIGHT_VERTEX, LIGHT_VERTEX_PARS, MAP_LIGHTING } from './mapSceneLight';
import { SKY_CUBE, SKY_LOOKUP } from './mapSceneSky';
import { WATER, WATER_PROJECT, WATER_VARYINGS } from './mapSceneWater';

/** What the vertex stage hands on, and the layer transforms both stages read; declared once for both. */
const VARYINGS = `
varying vec4 vTint;
varying vec3 vMapView;
#ifdef MAP_VERTEX_NORMAL
  varying vec3 vMapNormal;
#endif
${LIGHT_VARYINGS}
#ifdef MAP_PAINT
  varying vec4 vPaint;
#endif
${BLEND_VARYINGS}
${WATER_VARYINGS}
`;

/* ── vertex ───────────────────────────────────────────────────────────── */

const VERTEX_PARS = `${VARYINGS}
attribute vec4 tint;
uniform vec3 uvRowU;
uniform vec3 uvRowV;
uniform float depthLift;
// Grid steps, then the two octahedral normal bytes as one word (map_scene/geometry.rs); Three's position stays unread.
attribute vec4 mapPosition;
${LIGHT_VERTEX_PARS}
#ifdef MAP_PAINT
  attribute vec4 mapPaint;
#endif
#ifdef MAP_SECOND_UV
  attribute vec2 mapUv2;
  uniform vec4 uv2Transform;
#endif
${BLEND_VERTEX_PARS}
`;

// Quantised UVs and the material's UV transform are folded into two rows;
// the tint is stored sRGB encoded and interpolated linearly.
const VERTEX_UV = `
vMapUv = vec2(dot(uvRowU, vec3(MAP_UV, 1.0)), dot(uvRowV, vec3(MAP_UV, 1.0)));
vTint = vec4(mix(
  pow(tint.rgb * 0.9478672986 + 0.0521327014, vec3(2.4)),
  tint.rgb * 0.0773993808,
  vec3(lessThanEqual(tint.rgb, vec3(0.04045)))
), tint.a);
${LIGHT_VERTEX}
#ifdef MAP_VERTEX_NORMAL
  // Unfolded from the octahedron (map_scene/geometry.rs octahedral), Source Z up to world Y up as sourcePoint turns it.
  // Unit before it is interpolated, as VRF normalises per vertex: an unfolded vector is 0.58 to 1 long.
  // The low byte, then the high one, read as signed normalised bytes are.
  float high = floor(mapPosition.w * (1.0 / 256.0));
  vec2 octahedral = vec2(mapPosition.w - high * 256.0, high);
  octahedral -= 256.0 * step(128.0, octahedral);
  octahedral = max(octahedral / 127.0, -1.0);
  vec3 unfolded = vec3(octahedral, 1.0 - abs(octahedral.x) - abs(octahedral.y));
  unfolded.xy -= (step(0.0, unfolded.xy) * 2.0 - 1.0) * max(-unfolded.z, 0.0);
  vMapNormal = normalize(vec3(unfolded.x, unfolded.z, -unfolded.y));
#endif
#ifdef MAP_PAINT
  vPaint = mapPaint;
#endif
#ifdef MAP_SECOND_UV
  vec2 secondUv = mapUv2 * uv2Transform.xy + uv2Transform.zw;
#endif
${BLEND_VERTEX}
`;

// The lift is along the view ray, so the vertex covers the same pixels at a
// nearer depth.
const VERTEX_PROJECT = `
#include <project_vertex>
vMapView = -mvPosition.xyz;
gl_Position = projectionMatrix * vec4(mvPosition.xyz * (1.0 - depthLift / length(mvPosition.xyz)), 1.0);
${WATER_PROJECT}
`;

/* ── fragment ─────────────────────────────────────────────────────────── */

/**
 * Read by the light, the height blend and water. A lit surface has the interpolated vertex normal, as CS2 shades
 * with (VRF surface_base_vs vNormalOut); the side of a two-sided surface that is seen takes it reversed, unless the
 * material keeps it (F_DONT_FLIP_BACKFACE_NORMALS, VRF texturing.slang). An unlit surface has the face normal of the
 * side that is seen.
 */
const MAP_NORMAL = `/* The world space normal the side that is seen is shaded with. */
vec3 mapNormal() {
  #if defined(MAP_VERTEX_NORMAL)
    return normalize(gl_FrontFacing || keepBackNormals ? vMapNormal : -vMapNormal);
  #else
    return normalize(cross(dFdx(vMapView), dFdy(vMapView))) * mat3(viewMatrix);
  #endif
}`;

const FRAGMENT_PARS = `${VARYINGS}
uniform sampler2D tintMask;
uniform float tintCoverage;
uniform float colorBoost;
#ifdef MAP_VERTEX_NORMAL
  uniform bool keepBackNormals;
#endif
// A material's own options are uniforms, not defines, where every surface can afford them: a program each would
// cost more to link than they cost to draw.
uniform bool selfIlluminated;
uniform sampler2D selfIllumMask;
uniform vec3 selfIllumScale;
uniform float selfIllumAlbedo;
uniform vec2 selfIllumOffset;
uniform bool colorAdjusted;
uniform vec4 colorAdjust[3];
uniform bool colorAdjustClamped;
// How fog meets the surface (MapFogMode): MAP_FOG_TINT and the rest below.
uniform int fogMode;
#define MAP_FOG_TINT 0
#define MAP_FOG_FADE 1
#define MAP_FOG_MOD2X 2
#define MAP_FOG_PREMIXED 3
#define MAP_FOG_GLASS 4
#ifdef MAP_LIT_FROM_BEHIND
  // The light from behind comes through, in the albedo or a texture of its own, colour adjusted or not.
  uniform bool transmissive;
  uniform bool transmissiveMapped;
  uniform sampler2D transmissiveMap;
  uniform bool transmissiveAdjusted;
  uniform vec4 transmissiveAdjust[3];
  // The batch has the probes' light off its back.
  uniform bool backLit;
#endif
${DECAL_PARS}
// Rec. 709 luminance.
const vec3 LUMA = vec3(0.2125, 0.7154, 0.0721);

${LIGHT_PARS}
${MAP_NORMAL}
${SKY_LOOKUP}
${MAP_LIGHTING}
${FOG}

#ifdef MAP_WATER_REFLECTION
${SKY_CUBE}
#endif
`;

/**
 * The composites declare their own uniforms and sample `map`, so they go after
 * Three's `map_pars_fragment`, which declares it.
 */
const FRAGMENT_COMPOSITES = `
#include <clipping_planes_pars_fragment>
#ifdef MAP_BIPLANAR
${BIPLANAR}
#endif
#ifdef MAP_PROJECTED
${PROJECTED}
#endif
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

const FRAGMENT_ALBEDO = `
#if defined(MAP_BLEND_HEIGHT)
  diffuseColor *= blendHeightLayers();
#elif defined(MAP_BLEND_MASK)
  diffuseColor *= blendMaskedLayers();
#elif defined(MAP_PROJECTED)
  diffuseColor *= projectedColor();
#else
  #include <map_fragment>
#endif
`;

/**
 * A static overlay adjusts its texture colour before the tint when unlit, after the tint and the self illumination,
 * which sees the tinted colour, when lit (VRF csgo_static_overlay); so does foliage, which keeps it from going below
 * zero (VRF csgo_foliage).
 */
const COLOR_ADJUST = `
if (colorAdjusted) {
  vec4 adjusted = vec4(diffuseColor.rgb, 1.0);
  diffuseColor.rgb = vec3(dot(colorAdjust[0], adjusted), dot(colorAdjust[1], adjusted), dot(colorAdjust[2], adjusted));
  if (colorAdjustClamped) diffuseColor.rgb = max(diffuseColor.rgb, 0.0);
}
`;

/**
 * The colour the light from behind passes through (VRF ApplyTransmissiveColor): the tinted, adjusted albedo before the
 * decal texture, or the transmissive texture, which foliage may colour adjust as it does its albedo, times the vertex
 * tint.
 */
const TRANSMITTED = `
#ifdef MAP_LIT_FROM_BEHIND
  vec3 transmitted = diffuseColor.rgb;
  if (transmissive && transmissiveMapped) {
    vec4 own = vec4(texture2D(transmissiveMap, vMapUv).rgb, 1.0);
    if (transmissiveAdjusted) {
      own.rgb = vec3(dot(transmissiveAdjust[0], own), dot(transmissiveAdjust[1], own), dot(transmissiveAdjust[2], own));
    }
    transmitted = own.rgb * vTint.rgb;
  }
#endif
`;

const FRAGMENT_TINT = `
#ifdef MAP_VERTEX_FADE
  // An opaque surface fades out by its vertex alpha through a dither (VRF DiscardByVertexFade, with interleaved
  // gradient noise for its blue noise).
  float fadeNoise = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
  if (vTint.a <= 254.0 / 255.0 && vTint.a <= fadeNoise) discard;
#endif
#ifndef MAP_LIGHT_VERTEX
  ${COLOR_ADJUST}
#endif
// A height blend has tinted each of its layers already, and so has a mask blend with layer tints.
#if !defined(MAP_BLEND_HEIGHT) && !defined(MAP_LAYER_TINTS)
  #if defined(MAP_BLEND_MASK)
    diffuseColor.rgb *= mix(vec3(1.0), vTint.rgb, texture2D(tintMask, vLayerUv01.xy).r);
  #elif defined(MAP_PROJECTED)
    diffuseColor.rgb *= mix(vec3(1.0), vTint.rgb, sampleProjected(tintMask, projectedScale).r);
  #else
    vec3 tint = mix(vec3(1.0), vTint.rgb, texture2D(tintMask, vMapUv).r);
    #if defined(MAP_MODULATE)
      // The one mod2x factor the fog tints, csgo_decalmodulate's, is a colour tinted in linear light and encoded
      // after; an overlay tints its encoded factor (VRF ToBlendModeColor before ApplyTint).
      if (MAP_MODULATE < 1.0 && fogMode == MAP_FOG_TINT) {
        diffuseColor.rgb = sRGBTransferOETF(vec4(sRGBTransferEOTF(vec4(diffuseColor.rgb, 1.0)).rgb * tint, 1.0)).rgb;
      } else {
        diffuseColor.rgb *= tint;
      }
    #else
      diffuseColor.rgb *= tint;
    #endif
  #endif
#endif
diffuseColor.a *= mix(1.0, vTint.a, tintCoverage);
// Linear light the surface emits, added to its lit colour (VRF GetSelfIllumination), of the tinted albedo before
// the decal texture.
vec3 selfIllumination = vec3(0.0);
if (selfIlluminated) {
  selfIllumination = selfIllumScale * texture2D(selfIllumMask, vMapUv + selfIllumOffset).rgb
    * mix(vec3(1.0), diffuseColor.rgb, selfIllumAlbedo);
}
#ifdef MAP_LIGHT_VERTEX
  ${COLOR_ADJUST}
#endif
${TRANSMITTED}
${DECAL_TINT}
`;

/**
 * Cutouts draw with alpha to coverage into the multisampled target. csgo_environment and csgo_complex (VRF
 * texturing.slang, coverage by UV footprint) sharpen the edge to about a pixel around the cutoff, and give way to the
 * opacity itself where the texture is minified. The footprint is of the transformed colour coordinates: a layer
 * blend's raw base rows leave its layer 1 transform to vLayerUv01. The scene does not say which shader a surface had; csgo_foliage only
 * sharpens, but boosts the alpha of far leaves instead, so this one rule keeps both from thinning out with distance.
 */
const FRAGMENT_ALPHA_TEST = `
#ifdef USE_ALPHATEST
  float sharpened = clamp((diffuseColor.a - alphaTest) / max(fwidth(diffuseColor.a), 1e-6) + 0.5, 0.0, 1.0);
  #if defined(MAP_BLEND_HEIGHT) || defined(MAP_BLEND_MASK)
    vec2 footprint = fwidth(vLayerUv01.xy);
  #else
    vec2 footprint = fwidth(vMapUv);
  #endif
  diffuseColor.a = mix(sharpened, diffuseColor.a, clamp(4.0 * length(footprint), 0.0, 1.0));
  if (diffuseColor.a < 0.001) discard;
#endif
`;

/**
 * The fog, then the blend mode's mix by coverage, then the fade, in VRF's order (surface_shading.slang FinishSurface);
 * the material says which fog its shader takes (MapFogMode), by a uniform: the branch costs less than a program each.
 */
const FRAGMENT_OUTPUT = `
#if defined(MAP_WATER)
  gl_FragColor = shadeWater();
#else
  #ifdef MAP_LIGHT_VERTEX
    vec4 light = mapLighting();
    #ifdef MAP_BLEND_EFFECTS
      // Bent by the seam bevels.
      vec3 sunNormal = seamNormal;
    #else
      vec3 sunNormal = mapNormal();
    #endif
    vec3 behind;
    vec3 direct = mapDirect(sunNormal, light.a, behind);
    #ifdef MAP_LIT_FROM_BEHIND
      // A back face shaded with the reversed normal takes the probes' light off the back, which the game samples
      // along that normal, and the front's comes from behind it. The albedo takes the light in front, a
      // transmissive surface's own colour the light from behind (VRF ShadeSurface: TransmissiveDirect is not times
      // the albedo; lighting.slang, TRANSMISSIVE_GEOMETRIC_NORMAL).
      vec3 inFront = light.rgb;
      vec3 fromBehind = vMapBackLight;
      if (backLit && !(gl_FrontFacing || keepBackNormals)) {
        inFront = vMapBackLight;
        fromBehind = light.rgb;
      }
      outgoingLight *= inFront + direct;
      if (transmissive) outgoingLight += transmitted * (fromBehind + behind);
    #else
      outgoingLight *= light.rgb + direct;
    #endif
  #endif
  if (selfIlluminated) outgoingLight += selfIllumination;
  // An effect sheet's colour boost.
  outgoingLight *= colorBoost;
  #if defined(MAP_MODULATE)
    // A lit overlay's factor is shaded like any surface before its fog and mix (VRF RenderSurface); the mod2x one is
    // the encoded colour, lit as it is.
    vec4 modulated = vec4(outgoingLight, diffuseColor.a);
    if (fogMode == MAP_FOG_MOD2X) {
      modulated = mapFogMod2x(modulated);
    } else if (fogMode == MAP_FOG_PREMIXED) {
      // An unlit mod2x sheet mixes its factor towards grey by its alpha first, then takes the fog as an opaque
      // surface does, in linear light as the tint below, and blends as one (VRF csgo_unlitgeneric F_BLEND_MODE 3).
      vec3 premixed = mix(vec3(0.5), modulated.rgb, modulated.a);
      modulated = vec4(sRGBTransferOETF(vec4(mapFog(sRGBTransferEOTF(vec4(premixed, 1.0)).rgb, 1.0), 1.0)).rgb, 1.0);
    } else if (fogMode != MAP_FOG_FADE) {
      // A mod2x factor stays sRGB encoded: the fog tints its linear value (VRF csgo_decalmodulate).
      modulated.rgb = MAP_MODULATE < 1.0
        ? sRGBTransferOETF(vec4(mapFog(sRGBTransferEOTF(vec4(modulated.rgb, 1.0)).rgb, 1.0), 1.0)).rgb
        : mapFog(modulated.rgb, 1.0);
    }
    // Coverage fades the factor towards the value that leaves the pixel alone. A faded factor stays as it is: the
    // multiply blend does not read alpha.
    outgoingLight = mix(vec3(MAP_MODULATE), modulated.rgb, modulated.a);
  #else
    if (fogMode == MAP_FOG_FADE) {
      diffuseColor.a *= mapFogAttenuation();
    } else if (fogMode == MAP_FOG_GLASS) {
      // The fog dims the light the pane lets through and tints its own, but not the opaque share of its dust (VRF
      // csgo_glass.frag.slang GetGlassOutput, surface_glass.slang FogGlass).
      float glassCoverage = max(1.0 - (1.0 - diffuseColor.a) * mapFogAttenuation(), 1.0 / 255.0);
      vec3 dust = outgoingLight * diffuseColor.a;
      outgoingLight = mix(mapFog(dust, 1.0), dust, diffuseColor.a) / glassCoverage;
      diffuseColor.a = glassCoverage;
    } else {
      outgoingLight = mapFog(outgoingLight, 1.0);
    }
  #endif
  #include <opaque_fragment>
#endif
`;

/** Patches Three's MeshBasicMaterial shader, which onBeforeCompile hands over, into the map's surface shader. */
export function patchSurfaceShader(shader: WebGLProgramParametersWithUniforms): void {
  shader.vertexShader = VERTEX_PARS + shader.vertexShader
    .replace('#include <uv_vertex>', VERTEX_UV)
    .replace('#include <begin_vertex>', 'vec3 transformed = mapPosition.xyz;')
    .replace('#include <project_vertex>', VERTEX_PROJECT);
  shader.fragmentShader = FRAGMENT_PARS + shader.fragmentShader
    .replace('#include <clipping_planes_pars_fragment>', FRAGMENT_COMPOSITES)
    .replace('#include <map_fragment>', FRAGMENT_ALBEDO)
    .replace('#include <color_fragment>', FRAGMENT_TINT)
    .replace('#include <alphatest_fragment>', FRAGMENT_ALPHA_TEST)
    .replace('#include <opaque_fragment>', FRAGMENT_OUTPUT);
}
