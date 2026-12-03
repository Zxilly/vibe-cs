/**
 * GLSL of the utility effects: camera-facing instanced quads. Puffs (smoke,
 * explosion smoke, scorch) blend over the scene and are lit like the map;
 * glows (flames, fireballs, flash, sparks, fire light on the ground) add light.
 * Colours are scene contents, written as linear GLSL constants.
 */
import { GROUND_FIRE_SHADER } from './groundFireShader';
import { FIRE_BLOOM_SMOKE } from './fireBloomSmoke';
import { TONEMAP } from './mapSceneShaders';

const HE_LENS_DIRECT_SECONDS = 0.04;

/** Camera right, up and back in world space, from the rows of the view matrix. */
const CAMERA_AXES = `
vec3 cameraRight() { return vec3(viewMatrix[0][0], viewMatrix[1][0], viewMatrix[2][0]); }
vec3 cameraUp() { return vec3(viewMatrix[0][1], viewMatrix[1][1], viewMatrix[2][1]); }
vec3 cameraBack() { return vec3(viewMatrix[0][2], viewMatrix[1][2], viewMatrix[2][2]); }
`;

/* ── puffs ────────────────────────────────────────────────────────────── */

export const PUFF_VERTEX = `
${CAMERA_AXES}
attribute vec3 puffCentre;
/* size (half width), alpha, shade (albedo), kind: 0 billboard, 1 ground disc */
attribute vec4 puffShape;
/* seed, spin, thinning, ground height (world Y) */
attribute vec4 puffMotion;
attribute vec3 puffTint;
varying vec2 vCorner;
varying vec3 vWorld;
varying vec4 vShape;
varying vec4 vMotion;
varying vec3 vTint;
varying float vDepth;
varying vec4 vClip;
void main() {
  vec3 centre = (modelMatrix * vec4(puffCentre, 1.0)).xyz;
  vec2 corner = position.xy * 2.0;
  vec3 offset = puffShape.w < 0.5
    ? (cameraRight() * corner.x + cameraUp() * corner.y) * puffShape.x
    : vec3(corner.x, 0.0, -corner.y) * puffShape.x;
  vWorld = centre + offset;
  vCorner = corner;
  vShape = puffShape;
  vMotion = puffMotion;
  vTint = puffTint;
  vec4 view = viewMatrix * vec4(vWorld, 1.0);
  vDepth = -view.z;
  gl_Position = projectionMatrix * view;
  vClip = gl_Position;
}
`;

export const PUFF_FRAGMENT = `
${TONEMAP}${CAMERA_AXES}
#include <packing>
uniform sampler2D noiseMap;
uniform sampler2D sceneDepth;
uniform bool hasSceneDepth;
uniform vec2 depthRange;
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform vec3 ambientColor;
varying vec2 vCorner;
varying vec3 vWorld;
varying vec4 vShape;
varying vec4 vMotion;
varying vec3 vTint;
varying float vDepth;
varying vec4 vClip;
void main() {
  float r2 = dot(vCorner, vCorner);
  if (r2 >= 1.0) discard;
  float spin = vMotion.y;
  vec2 turned = mat2(cos(spin), sin(spin), -sin(spin), cos(spin)) * vCorner;
  vec2 uv = turned * 0.3 + vMotion.x * vec2(17.0, 31.0);
  float coarse = texture2D(noiseMap, uv).r;
  float fine = texture2D(noiseMap, uv * 2.2 + vec2(0.37, 0.61)).g;
  float noise = coarse * 0.75 + fine * 0.25;
  // A soft ball whose rim the noise eats into; thinning opens holes from the rim in.
  float density = (1.0 - r2) * (0.5 + 1.0 * noise) - vMotion.z * (0.25 + 0.75 * noise);
  float alpha = smoothstep(0.0, 0.5, density) * vShape.y;
  if (hasSceneDepth) {
    vec2 uvDepth = vClip.xy / vClip.w * 0.5 + 0.5;
    float surface = texture2D(sceneDepth, uvDepth).r;
    float distanceToSurface = -perspectiveDepthToViewZ(surface, depthRange.x, depthRange.y) - vDepth;
    alpha *= smoothstep(0.0, 22.0, distanceToSurface);
  } else {
    alpha *= smoothstep(vMotion.w, vMotion.w + 14.0, vWorld.y);
  }
  alpha *= smoothstep(12.0, 72.0, vDepth);
  if (alpha < 0.004) discard;
  vec3 colour;
  if (vShape.w < 0.5) {
    // The puff as a lumpy sphere: its normal lit by the map's sun and a sky-like ambient.
    vec2 bump = (vec2(coarse, fine) - 0.5) * 0.7;
    vec3 normal = normalize(cameraRight() * (vCorner.x + bump.x) + cameraUp() * (vCorner.y + bump.y)
      + cameraBack() * sqrt(1.0 - r2));
    float sun = clamp((dot(normal, sunDirection) + 0.35) / 1.35, 0.0, 1.0);
    float sky = 0.8 + 0.2 * normal.y;
    vec3 light = ambientColor * sky + sunColor * sun * 0.32;
    colour = mapTonemap(vTint * vShape.z * light * (0.88 + 0.24 * noise));
  } else {
    colour = vec3(vShape.z);
  }
  gl_FragColor = vec4(colour, alpha);
  #include <colorspace_fragment>
}
`;

/* ── glows ────────────────────────────────────────────────────────────── */

/** The most a sprite moves towards the camera, in world units. */
export const SPRITE_PULL = 40;

export const GLOW_VERTEX = `
${CAMERA_AXES}
#ifdef HE_FLARE
#include <packing>
uniform sampler2D sceneDepth;
uniform bool hasSceneDepth;
uniform vec2 depthRange;
#ifndef EFFECTS_BLOOM
attribute vec4 heHeatRect;
attribute vec4 heFlameRect;
attribute vec4 heSmokeRect;
attribute vec4 heSmokeCrop;
varying vec2 vHeHeatUv;
varying vec2 vHeFlameUv;
varying vec2 vHeSmokeUv;
varying vec4 vHeSmokeCrop;
#endif
float lensVisibility(vec2 uv, float depth) {
  if (any(lessThan(uv, vec2(0.))) || any(greaterThan(uv, vec2(1.)))) return 0.;
  float surface = -perspectiveDepthToViewZ(texture2D(sceneDepth, uv).r, depthRange.x, depthRange.y);
  return smoothstep(-8., 8., surface - depth);
}
#endif
attribute vec3 glowCentre;
#ifdef EFFECTS_BLOOM
varying vec3 vBloomPosition;
#endif
#ifdef FIRE_ATLAS
attribute vec4 fireCropped;
attribute vec4 fireUncropped;
varying vec2 vFireUv;
#endif
#if defined(FIRE_ATLAS) || defined(HE_FLARE)
varying vec4 vSpriteClip;
varying float vSpriteDepth;
#endif
/* Half-width, height, kind (negative fire layers, 0 tongue, 1 sprite, 2 floor, 3 flare), intensity. */
attribute vec4 glowShape;
/* Seed, time or trail lift, cover or Molotov trail violet. Receiver tiles pack corner weights. */
attribute vec3 glowMotion;
attribute vec3 glowColor;
varying vec2 vCorner;
varying vec4 vShape;
varying vec3 vMotion;
varying vec3 vColor;
#ifdef INCENDIARY_FIRE
float alphaReferenceCurve(float age, vec2 start, vec2 end, vec2 slopes) {
  float duration = end.x - start.x;
  float t = clamp((age - start.x) / duration, 0., 1.);
  return mix(start.y, end.y, t * t * (3. - 2. * t)) + duration * t * (1. - t) * mix(slopes.x, -slopes.y, t);
}
float gasAlphaReference(float age) {
  // ExtraData2 is the collection-age curve in incendiary_child_flame03a.
  vec2 middle = vec2(7.399256, 0.356872);
  if (age < 7.) return 0.001;
  float extra = age < middle.x
    ? alphaReferenceCurve(age, vec2(7., 0.999), middle, vec2(-1.60831, -1.009))
    : alphaReferenceCurve(age, middle, vec2(8., -0.01), vec2(-1.009, -0.610697));
  return 1. - extra;
}
#endif
void main() {
  #ifdef EFFECTS_BLOOM
  // Only authored sprites have a second draw in the effects bloom target.
  #ifdef HE_FLARE
  bool authored = glowShape.z > 2.5 && glowShape.z < 4.5;
  #else
  bool authored = glowShape.z >= -2.5 && glowShape.z <= 0.5;
  #endif
  if (!authored || glowShape.w <= 0.0) {
    gl_Position = vec4(2., 2., 2., 1.);
    return;
  }
  #endif
  vec3 centre = (modelMatrix * vec4(glowCentre, 1.0)).xyz;
  vec2 corner = position.xy * 2.0;
  vec3 offset;
  if (glowShape.z < 0.5) {
    #ifdef FIRE_ATLAS
      if (glowShape.z > -2.5) {
        // Clip the quad itself to its packed rectangle while retaining its place in the untrimmed frame.
        // The Source sheet is top-down. Keep its vertical axis when unpacking the frame.
        // A blank atlas frame collapses to a point, producing no fragments.
        vFireUv = mix(fireCropped.xy, fireCropped.zw, vec2(corner.x, -corner.y) * 0.5 + 0.5);
        vec2 local = (vFireUv - fireUncropped.xy) / (fireUncropped.zw - fireUncropped.xy);
        corner = vec2(local.x, 1.0 - local.y) * 2.0 - 1.0;
      }
    #endif
    vec3 toCamera = normalize(cameraPosition - centre);
    if (glowShape.z < -1.5) {
      #ifdef INCENDIARY_FIRE
      if (glowShape.z >= -2.) {
        float lift = glowMotion.y;
        float horizontal = sqrt(max(0., 1. - lift * lift));
        vec3 axis = vec3(cos(glowMotion.x) * horizontal, -lift, -sin(glowMotion.x) * horizontal);
        vec3 across = cross(axis, toCamera);
        across = length(across) > 0.001 ? normalize(across) : cameraRight();
        float along = corner.y * 0.5 + 0.5;
        float head = glowShape.z == -1.75 ? 0.2 : 0.8;
        offset = across * corner.x * glowShape.x * mix(0.25, 1., along) + axis * (head - along) * glowShape.y;
      } else
      #elif defined(FIRE_ATLAS)
      if (glowShape.z == -2.) {
        float lift = glowMotion.y;
        float horizontal = sqrt(max(0., 1. - lift * lift));
        vec3 axis = vec3(-cos(glowMotion.x) * horizontal, lift, sin(glowMotion.x) * horizontal);
        vec3 across = cross(axis, toCamera);
        across = length(across) > 0.001 ? normalize(across) : cameraRight();
        float along = corner.y * 0.5 + 0.5;
        offset = across * corner.x * glowShape.x * mix(1., 0.25, along) + axis * along * glowShape.y;
      } else
      #endif
      {
        // Follow the exposed arc on the floor, with a short lift towards the tip.
        vec3 trail = normalize(vec3(-cos(glowMotion.x), 0.68, sin(glowMotion.x)));
        vec3 across = cross(trail, toCamera);
        across = length(across) > 0.001 ? normalize(across) : cameraRight();
        offset = across * corner.x * glowShape.x + trail * (corner.y * 0.5 + 0.5) * glowShape.y;
      }
    } else {
      #ifdef FIRE_ATLAS
      // Source RenderSprites places the cropped frame around the particle's centre.
      // Roll in the view plane before clipping the lower half against scene depth.
      float roll = glowMotion.x;
      vec2 card = mat2(cos(roll), sin(roll), -sin(roll), cos(roll)) * corner;
      #ifdef INCENDIARY_FIRE
      if (glowShape.z == 0.375) card = corner * vec2(glowMotion.x, 1.);
      if (glowShape.z == 0.4375) {
        float lift = glowMotion.y;
        float horizontal = sqrt(max(0., 1. - lift * lift));
        vec3 axis = vec3(cos(roll) * horizontal, lift, -sin(roll) * horizontal);
        vec3 along = axis - dot(axis, toCamera) * toCamera;
        along = length(along) > 0.001 ? normalize(along) : cameraUp();
        vec3 across = normalize(cross(along, toCamera));
        offset = across * corner.x * glowShape.x + along * corner.y * glowShape.y;
      } else
      if (glowShape.z == -0.75) offset = vec3(card.x, 0., -card.y) * glowShape.x;
      else
      #endif
      offset = (cameraRight() * card.x + cameraUp() * card.y) * glowShape.x;
      #else
      float steep = smoothstep(0.55, 0.95, abs(toCamera.y));
      vec3 up = normalize(mix(vec3(0.0, 1.0, 0.0), cameraUp(), steep));
      centre += toCamera * glowShape.y * 0.6 * steep;
      offset = cameraRight() * corner.x * glowShape.x + up * (corner.y * 0.5 + 0.5) * glowShape.y;
      #endif
    }
  } else if (glowShape.z < 1.5) {
    // A little towards the camera, so a burst at the floor is not cut along it;
    // never far enough to come through a wall between it and the camera.
    centre += normalize(cameraPosition - centre) * min(glowShape.x, ${SPRITE_PULL.toFixed(1)});
    offset = (cameraRight() * corner.x + cameraUp() * corner.y) * glowShape.x;
  } else if (glowShape.z == 4.) {
    // The sheet's nonzero alpha occupies 16 of the 256 rows.
    corner.y *= 0.07;
    offset = cameraRight() * corner.x * glowShape.x + cameraUp() * corner.y * glowShape.y;
  } else if (glowShape.z > 2.5) {
    float angle = glowMotion.x;
    vec2 rotated = mat2(cos(angle), sin(angle), -sin(angle), cos(angle)) * corner;
    offset = (cameraRight() * rotated.x + cameraUp() * rotated.y) * glowShape.x;
  } else {
    offset = vec3(corner.x, 0.0, -corner.y) * glowShape.x;
  }
  vCorner = corner;
  vShape = glowShape;
  vMotion = glowMotion;
  vColor = glowColor;
  #ifdef HE_FLARE
  #ifndef EFFECTS_BLOOM
  // The exposed lens and the brief lens's tail only need quarter-resolution bloom.
  if (glowShape.z == 4. && (glowMotion.x == 1. || glowMotion.y >= ${HE_LENS_DIRECT_SECONDS})) {
    gl_Position = vec4(2., 2., 2., 1.);
    return;
  }
  vec2 sheetUv = vec2(corner.x, -corner.y) * 0.5 + 0.5;
  vHeHeatUv = mix(heHeatRect.xy, heHeatRect.zw, sheetUv);
  vHeFlameUv = mix(heFlameRect.xy, heFlameRect.zw, sheetUv);
  vHeSmokeUv = mix(heSmokeRect.xy, heSmokeRect.zw, sheetUv);
  vHeSmokeCrop = heSmokeCrop;
  #endif
  if (glowShape.z == 4. && hasSceneDepth) {
    vec4 clip = projectionMatrix * viewMatrix * vec4(centre, 1.);
    if (clip.w <= depthRange.x) {
      gl_Position = vec4(2., 2., 2., 1.);
      return;
    }
    vec2 uv = clip.xy / clip.w * 0.5 + 0.5;
    vec2 proxy = vec2(projectionMatrix[0][0], projectionMatrix[1][1]) * 16. / clip.w;
    // A visible part of the 32-unit proxy can emit a screen-space halo.
    // A solid surface covering the whole proxy blocks the entire card.
    float visible = lensVisibility(uv, clip.w) * 2.
      + lensVisibility(uv + vec2(proxy.x, 0.), clip.w)
      + lensVisibility(uv - vec2(proxy.x, 0.), clip.w)
      + lensVisibility(uv + vec2(0., proxy.y), clip.w)
      + lensVisibility(uv - vec2(0., proxy.y), clip.w);
    if (visible == 0.) {
      gl_Position = vec4(2., 2., 2., 1.);
      return;
    }
    vShape.w *= visible / 6.;
  }
  #endif
  #ifdef FIRE_ATLAS
  // The main and center RenderSprites passes fade tint and alpha by the
  // particle radius relative to eye distance (Source 2 Viewer, FadeCard).
  if (glowShape.z >= -1.0 && glowShape.z < 0.5) {
    float distanceToEye = max(length(cameraPosition - centre), 0.0001);
    vec2 bounds = vec2(0.45, 0.575);
    #ifdef INCENDIARY_FIRE
    // The contact burst retains coverage closer to the camera than the sustained flame cards.
    if (glowShape.z == 0.375) bounds = vec2(0.8, 0.925);
    // The gas renderer relaxes its close-camera fade as the fire grows.
    if (glowShape.z == 0.25) bounds = mix(bounds, vec2(95., 2.), clamp(glowMotion.y - 0.5, 0., 1.));
    #endif
    float ratio = glowShape.x / distanceToEye;
    #ifdef INCENDIARY_FIRE
    float fade = ratio <= bounds.x ? 1. : ratio > bounds.y ? 0. : (bounds.y - ratio) / (bounds.y - bounds.x);
    #else
    float fade = ratio <= bounds.x ? 1. : ratio >= bounds.y ? 0. : (bounds.y - ratio) / (bounds.y - bounds.x);
    #endif
    vColor *= fade;
    vShape.w *= fade;
    if (vShape.w < 1.0 / 255.0) {
      gl_Position = vec4(2., 2., 2., 1.);
      return;
    }
  }
  #endif
  #ifdef INCENDIARY_FIRE
  if (glowShape.z == 0.25) vMotion.y = gasAlphaReference(glowMotion.y);
  #endif
  #ifdef EFFECTS_BLOOM
  #ifdef INCENDIARY_FIRE
  // Distant ground ribbons and fill already feed scene bloom. Fade their
  // duplicate contribution as the footprint gets small in the quarter target.
  if (glowShape.z < -0.5) {
    float angularRadius = glowShape.x / max(length(cameraPosition - centre), 0.0001);
    vShape.w *= smoothstep(0.065, 0.11, angularRadius);
    if (vShape.w <= 0.) {
      gl_Position = vec4(2., 2., 2., 1.);
      return;
    }
  }
  #endif
  vBloomPosition = centre + offset;
  #endif
  vec4 view = viewMatrix * vec4(centre + offset, 1.0);
  gl_Position = projectionMatrix * view;
  #if defined(FIRE_ATLAS) || defined(HE_FLARE)
    vSpriteClip = gl_Position;
    vSpriteDepth = -view.z;
  #endif
}
`;

export const GLOW_FRAGMENT = `
#if defined(FIRE_ATLAS) || defined(HE_FLARE)
#include <packing>
uniform sampler2D sceneDepth;
uniform bool hasSceneDepth;
uniform vec2 depthRange;
varying vec4 vSpriteClip;
varying float vSpriteDepth;
float spriteDepthFade(float width) {
  if (!hasSceneDepth) return 1.0;
  float surface = texture2D(sceneDepth, vSpriteClip.xy / vSpriteClip.w * 0.5 + 0.5).r;
  float gap = -perspectiveDepthToViewZ(surface, depthRange.x, depthRange.y) - vSpriteDepth;
  return smoothstep(0.0, width, gap);
}
#endif
#ifdef HE_FLARE
uniform sampler2D heFlare;
uniform sampler2D heLens;
#ifndef EFFECTS_BLOOM
uniform sampler2D heHeat;
uniform sampler2D heFlame;
uniform sampler2D heSmoke;
varying vec2 vHeHeatUv;
varying vec2 vHeFlameUv;
varying vec2 vHeSmokeUv;
varying vec4 vHeSmokeCrop;
#endif
#endif
varying vec2 vCorner;
varying vec3 vMotion;
#ifdef FIRE_ATLAS
${GROUND_FIRE_SHADER}
#endif
#ifdef EFFECTS_BLOOM
${FIRE_BLOOM_SMOKE}
#endif
uniform sampler2D noiseMap;
varying vec4 vShape;
varying vec3 vColor;
#ifdef HE_FLARE
vec4 sampleHeFlare() {
  vec4 flare = texture2D(heFlare, vec2(vCorner.x, -vCorner.y) * 0.5 + 0.5);
  return vec4(flare.rgb * vColor, flare.a * spriteDepthFade(40.0));
}
vec4 sampleHeLens() {
  vec4 lens = texture2D(heLens, vec2(vCorner.x, -vCorner.y) * 0.5 + 0.5);
  return vec4(lens.rgb * vColor, lens.a);
}
#ifndef EFFECTS_BLOOM
vec3 heHeatRamp(float heat) {
  // VPCF tint stops at 0, .95 and 1, converted from authored sRGB to linear.
  const vec3 orange = vec3(1., 0.066626, 0.008023);
  const vec3 hot = vec3(1., 0.171441, 0.051269);
  return mix(orange * min(heat / 0.95, 1.), hot, smoothstep(0.95, 1., heat));
}
#endif
#endif
/* Dull red through orange to a pale yellow core, in linear light. */
vec3 flameRamp(float heat) {
  return vec3(0.9, 0.2, 0.03) * smoothstep(0.0, 0.45, heat)
    + vec3(0.1, 0.36, 0.07) * smoothstep(0.4, 0.95, heat)
    + vec3(0.0, 0.2, 0.3) * smoothstep(1.0, 1.3, heat);
}
#ifdef FLASH_SPRITE
uniform sampler2D flashMap;
#endif
void main() {
  #ifdef FLASH_SPRITE
  vec2 uv = vCorner * vec2(0.5, -0.5) + 0.5;
  float luma = dot(texture2D(flashMap, uv).rgb, vec3(0.2126, 0.7152, 0.0722));
  gl_FragColor = vec4(vColor, 1.0);
  #include <colorspace_fragment>
  gl_FragColor = vec4(gl_FragColor.rgb * (luma * vShape.w), 0.0);
  #else
  float kind = vShape.z;
  vec3 colour;
  float strength;
  #ifdef EFFECTS_BLOOM
  // The independent render target has no map depth attachment. Reject covered
  // fragments against the same depth used to feather the direct pass.
  if (!hasSceneDepth) discard;
  #ifdef HE_FLARE
  vec4 flare = kind > 3.5 ? sampleHeLens() : sampleHeFlare();
  float lensGain = vMotion.y < ${HE_LENS_DIRECT_SECONDS} ? (vMotion.x == 1. ? 2.35 : 2.0) : 2.25;
  colour = (kind > 3.5 ? lensGain : 16.0) * flare.rgb;
  strength = flare.a;
  #else
  shadeGroundFire(kind, vColor, colour, strength);
  #endif
  float alpha = strength * vShape.w;
  #ifdef INCENDIARY_FIRE
  alpha = clamp(alpha, 0., 1.);
  #endif
  if (alpha <= 0.) discard;
  alpha *= fireBloomTransmission();
  #ifdef HE_FLARE
  float cover = vMotion.z;
  #elif defined(INCENDIARY_FIRE)
  // The trail's bloom renderer is HALF_BLEND_ADD. Its direct renderer is ALPHA.
  float cover = kind < -1.5 ? 0.5 : vMotion.z;
  #else
  float cover = 0.;
  #endif
  gl_FragColor = vec4(colour * alpha, clamp(alpha * cover, 0., 1.));
  #else
  #ifdef HE_FLARE
  if (kind > 4.5) {
    float exposed = vShape.y;
    float cardEdge = 1. - smoothstep(0.65 + 0.11 * exposed, 1., length(vCorner));
    if (cardEdge <= 0.) discard;
    float envelope = vShape.w * spriteDepthFade(18.0 - 8.0 * exposed) * cardEdge;
    if (envelope <= 0.) discard;
    float heat = cardEdge * texture2D(heHeat, vHeHeatUv).r;
    float flame = vMotion.z > 0.5 ? cardEdge * texture2D(heFlame, vHeFlameUv).r : 0.;
    bool insideSmoke = all(greaterThanEqual(vHeSmokeUv, vHeSmokeCrop.xy)) && all(lessThanEqual(vHeSmokeUv, vHeSmokeCrop.zw));
    vec4 smoke = insideSmoke ? texture2D(heSmoke, vHeSmokeUv) : vec4(0.);
    if (smoke.a + heat + flame <= 0.) discard;
    float ignition = 1. - smoothstep(0.04, 0.24, vMotion.y);
    // Hot exposed lobes emit more light independently of the soot's coverage.
    vec3 emissive = mix(0.40, 2.2, ignition) * (1. + 0.7 * exposed) * heHeatRamp(heat * (1. - 0.233 * exposed))
      + mix(0.16, 4., ignition) * (1. + 1.8 * exposed) * heHeatRamp(flame * (1. - 0.402 * exposed));
    float relief = clamp(0.85 + (smoke.r - 0.34) * 5., 0.28, 2.0);
    vec3 smoky = smoke.rgb * relief * (1. + 1.25 * exposed)
      * mix(vec3(0.92, 0.22, 0.065), vec3(0.43, 0.26, 0.13), ignition);
    float cover = smoke.a;
    gl_FragColor = vec4(cover * smoky + emissive, 1.0);
    #include <colorspace_fragment>
    gl_FragColor = vec4(gl_FragColor.rgb * envelope, cover * envelope);
    return;
  }
  vec4 flare = kind > 3.5 ? sampleHeLens() : sampleHeFlare();
  gl_FragColor = vec4((kind > 3.5 ? 1. : 4.) * flare.rgb, 1.);
  #include <colorspace_fragment>
  float alpha = flare.a * vShape.w;
  gl_FragColor = vec4(gl_FragColor.rgb * alpha, alpha * vMotion.z);
  #else
  if (kind < -2.5) {
    // On devices without the sheet format, draw the same trails with a noisy
    // taper and the weapon's fringe colour.
    float t = vCorner.y * 0.5 + 0.5;
    vec2 uv = vec2(vCorner.x * 0.28 + vMotion.x, 0.65 * t - vMotion.y);
    float noise = texture2D(noiseMap, uv).g;
    float detail = texture2D(noiseMap, uv * 3.7 + vec2(0.17, t * 0.3)).r;
    float x = abs(vCorner.x + (noise - 0.5) * t);
    // The blue-violet ramp stays cool deeper into the flame than the cyan ramp.
    float violet = smoothstep(0.25, 0.7, vColor.b - vColor.g);
    float width = (0.23 + 0.39 * noise) * (1.0 + 0.22 * violet) * (1.0 - 0.8 * t);
    float body = 1.0 - smoothstep(0., width, x);
    float flicker = smoothstep(0.23 - 0.1 * violet, 0.65, 0.35 * noise + 0.65 * detail);
    strength = body * flicker * smoothstep(0., 0.2, t) * (1.0 - smoothstep(0.45, 0.95, t));
    colour = mix(vColor, vec3(0.98, 0.72, 0.4), mix(0.5, 0.08, violet) * body * flicker);
    #ifdef FIRE_ATLAS
    strength *= spriteDepthFade(3.0);
    #endif
  } else if (kind < 0.5) {
    #ifdef FIRE_ATLAS
    shadeGroundFire(kind, vColor, colour, strength);
    #else
    float height = vCorner.y * 0.5 + 0.5;
    float time = vMotion.y;
    vec2 uv = vec2(vCorner.x * 0.25 + vMotion.x * 7.0, height * 0.5 - time * 1.3);
    float coarse = texture2D(noiseMap, uv).r;
    float fine = texture2D(noiseMap, uv * 2.4 + vec2(0.31, -time * 0.7)).g;
    // Wide at the base, licking upwards: the noise rises through it, sways the
    // upper part and tears the tip into separate wisps.
    float x = vCorner.x + (coarse - 0.5) * 1.2 * height;
    float width = 0.95 * sqrt(max(1.0 - height, 0.0)) * smoothstep(-0.1, 0.12, height);
    float body = 1.0 - abs(x) / max(width, 1e-3);
    float heat = clamp(body * 1.3 - height * 0.6 + (fine - 0.5) * (0.4 + 0.9 * height), 0.0, 1.3);
    colour = flameRamp(heat);
    // Cool the broken fringe at the base while preserving its linear luminance.
    float coolHeat = smoothstep(0.045, 0.14, heat) * (1.0 - smoothstep(0.26, 0.54, heat));
    float coolHeight = 1.0 - smoothstep(0.16, 0.45, height);
    float coolSide = smoothstep(0.28, 0.62, abs(x));
    float mottling = smoothstep(0.22, 0.50, 0.65 * fine + 0.35 * coarse);
    vec3 violet = mix(vec3(0.035, 0.009, 0.32), vec3(0.35, 0.022, 0.25), smoothstep(0.085, 0.30, heat));
    const vec3 lumaWeights = vec3(0.2126, 0.7152, 0.0722);
    violet *= dot(lumaWeights, colour) / dot(lumaWeights, violet);
    colour = mix(colour, violet, 0.65 * coolHeat * coolHeight * coolSide * mottling);
    strength = smoothstep(0.02, 0.3, heat) * smoothstep(0.0, 0.12, height);
    #endif
  } else if (kind < 1.5) {
    float r2 = dot(vCorner, vCorner);
    float core = exp(-r2 * 10.0);
    strength = (core + exp(-r2 * 3.2) * 0.55) * (1.0 - smoothstep(0.8, 1.0, r2));
    colour = mix(vColor, vec3(1.0), core * 0.45);
  #if defined(FIRE_ATLAS) && !defined(INCENDIARY_FIRE)
  } else if (kind == 2.25) {
    vec2 tile = vCorner * 0.5 + 0.5;
    strength = mix(mix(vMotion.x, vMotion.y, tile.x), mix(vMotion.z, vShape.y, tile.x), tile.y);
    colour = vColor;
  #endif
  } else {
    float r = length(vCorner);
    float noise = texture2D(noiseMap, vCorner * 0.3 + vMotion.x * 5.0 + vec2(vMotion.y * 0.05)).r;
    strength = pow(max(1.0 - r, 0.0), 2.0) * (0.7 + 0.6 * noise);
    colour = vColor;
  }
  // Premultiplied: light added, plus a share of cover so the colour holds over bright floors.
  gl_FragColor = vec4(colour, 1.0);
  #include <colorspace_fragment>
  #ifdef INCENDIARY_FIRE
  float alpha = clamp(strength * vShape.w, 0., 1.);
  gl_FragColor = vec4(gl_FragColor.rgb * alpha, alpha * vMotion.z);
  #else
  #if defined(FIRE_ATLAS)
  float cover = kind == -2. ? 0.45 : kind == 2.25 ? 0. : vMotion.z;
  #else
  float cover = vMotion.z;
  #endif
  gl_FragColor = vec4(gl_FragColor.rgb * strength * vShape.w, clamp(strength * vShape.w * cover, 0.0, 1.0));
  #endif
  #endif
  #endif
  #endif
}
`;
