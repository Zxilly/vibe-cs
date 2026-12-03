/** Ground-fire sprite passes. Emission and premultiplied blending follow Source 2 Viewer
 * eae48c0, Renderer/Shaders/particle_spritecard.frag.slang (ValveResourceFormat, MIT). */
export const GROUND_FIRE_SHADER = `
uniform sampler2D fireAtlas;
uniform sampler2D outlineAtlas;
uniform sampler2D centerAtlas;
#ifdef INCENDIARY_FIRE
uniform sampler2D ignitionAtlas;
#else
uniform sampler2D gasAtlas;
uniform vec4 molotovRadiance;
#endif
varying vec2 vFireUv;
// Colour lookup from the primary molotov_groundfire_main_fancy sprite renderer.
vec3 fireGradient(float x, bool incendiaryFlame) {
  vec3 color = vec3(0.0);
  vec3 stops = incendiaryFlame ? vec3(0.330749, 0.509044, 0.669251) : vec3(0.064599, 0.170543, 0.258398);
  color = mix(color, vec3(128., 10., 10.), clamp(x / stops.x, 0., 1.));
  color = mix(color, vec3(167., 55., 46.), clamp((x - stops.x) / (stops.y - stops.x), 0., 1.));
  color = mix(color, vec3(210., 92., 29.), clamp((x - stops.y) / (stops.z - stops.y), 0., 1.));
  color = mix(color, vec3(210., 146., 97.), clamp((x - stops.z) / (0.839793 - stops.z), 0., 1.));
  color = mix(color, vec3(255., 235., 201.), clamp((x - 0.839793) / (0.945736 - 0.839793), 0., 1.));
  color = mix(color, vec3(255., 241., 218.), clamp((x - 0.945736) / (0.953488 - 0.945736), 0., 1.));
  float white = incendiaryFlame ? 0.97416 : 1.;
  color = mix(color, vec3(255.), clamp((x - 0.953488) / (white - 0.953488), 0., 1.));
  if (incendiaryFlame) color = mix(color, vec3(9., 0., 0.), clamp((x - 0.97416) / (1. - 0.97416), 0., 1.));
  return sRGBTransferEOTF(vec4(color / 255., 1.)).rgb;
}
// Groundfire outlines use a separate luminance ramp on each weapon's trail sheet.
vec3 outlineGradient(float x) {
  #ifdef INCENDIARY_FIRE
  vec3 color = mix(vec3(0.), vec3(0., 255., 255.), clamp(x / 0.400517, 0., 1.));
  color = mix(color, vec3(222., 199., 109.), clamp((x - 0.400517) / (0.751938 - 0.400517), 0., 1.));
  color = mix(color, vec3(255., 255., 189.), clamp((x - 0.751938) / (1. - 0.751938), 0., 1.));
  #else
  vec3 color = mix(vec3(0.), vec3(21., 21., 199.), clamp((x - 0.038760) / (0.395349 - 0.038760), 0., 1.));
  color = mix(color, vec3(108., 10., 128.), clamp((x - 0.395349) / (0.496124 - 0.395349), 0., 1.));
  color = mix(color, vec3(167., 55., 46.), clamp((x - 0.496124) / (0.635659 - 0.496124), 0., 1.));
  color = mix(color, vec3(210., 92., 29.), clamp((x - 0.635659) / (0.702842 - 0.635659), 0., 1.));
  color = mix(color, vec3(210., 146., 97.), clamp((x - 0.702842) / (0.803618 - 0.702842), 0., 1.));
  color = mix(color, vec3(255., 235., 201.), clamp((x - 0.803618) / (0.927649 - 0.803618), 0., 1.));
  color = mix(color, vec3(255., 241., 218.), clamp((x - 0.927649) / (0.950904 - 0.927649), 0., 1.));
  color = mix(color, vec3(255.), clamp((x - 0.950904) / (1. - 0.950904), 0., 1.));
  #endif
  return sRGBTransferEOTF(vec4(color / 255., 1.)).rgb;
}

void shadeGroundFire(float kind, vec3 particleTint, out vec3 colour, out float strength) {
  const vec3 luma = vec3(0.2125, 0.7154, 0.0721);
  #ifdef INCENDIARY_FIRE
  if (kind == 0.375) {
    vec4 texel = texture2D(ignitionAtlas, vFireUv);
    #ifdef EFFECTS_BLOOM
    vec3 tint = sRGBTransferEOTF(vec4(vec3(248., 135., 109.) / 255., 1.)).rgb;
    colour = 16. * texel.rgb * tint * particleTint;
    float alpha = dot(texel.rgb, vec3(0.299, 0.587, 0.114));
    #else
    colour = 2. * texel.rgb * particleTint;
    float alpha = texel.a;
    #endif
    if (alpha <= 0.) discard;
    strength = alpha * spriteDepthFade(22.);
    if (strength <= 0.) discard;
    return;
  }
  if (kind == 0.4375) {
    vec4 spray = texture2D(fireAtlas, vFireUv);
    colour = 8. * spray.rgb * particleTint;
    strength = spray.a * spriteDepthFade(15.);
    return;
  }
  #endif
  #ifndef INCENDIARY_FIRE
  if (kind == 0.25) {
    vec4 gas = texture2D(gasAtlas, vFireUv);
    vec3 hot = gas.rgb * particleTint;
    #ifdef EFFECTS_BLOOM
    colour = molotovRadiance.w * hot;
    #else
    colour = molotovRadiance.z * mix(hot, vec3(dot(hot, luma)), 0.15);
    #endif
    strength = gas.a * spriteDepthFade(20.);
    return;
  }
  if (kind == -0.25) {
    vec4 texel = texture2D(fireAtlas, vFireUv);
    #ifdef EFFECTS_BLOOM
    colour = molotovRadiance.y * texel.rgb * particleTint;
    #else
    colour = molotovRadiance.x * texel.rgb * particleTint;
    #endif
    strength = texel.a * spriteDepthFade(30.);
    return;
  }
  #endif
  if (kind < -1.5) {
    vec4 texel = texture2D(outlineAtlas, vFireUv);
    #ifdef INCENDIARY_FIRE
    // The HDR sheet stores its coverage in RGB luminance (RGBA_RGBALPHA).
    texel.a = clamp(dot(texel.rgb, vec3(0.299, 0.587, 0.114)), 0., 1.);
    #endif
    float ramp = dot(sRGBTransferOETF(vec4(texel.rgb * texel.a, 1.)).rgb, luma);
    #ifdef INCENDIARY_FIRE
    colour = outlineGradient(ramp) * particleTint;
    strength = texel.a * spriteDepthFade(3.);
    #else
    vec3 mapped = texel.rgb * outlineGradient(ramp) * particleTint;
    #ifdef EFFECTS_BLOOM
    colour = 4. * mapped;
    strength = texel.a * spriteDepthFade(3.);
    #else
    colour = 6. * mapped;
    strength = min(1., 2. * texel.a * texel.a) * spriteDepthFade(3.);
    #endif
    #endif
  } else {
    #ifdef INCENDIARY_FIRE
    if (kind == 0.25) {
      vec4 gas = texture2D(fireAtlas, vFireUv);
      vec3 hot = gas.rgb * particleTint;
      #ifdef EFFECTS_BLOOM
      colour = 4. * mix(hot, vec3(dot(hot, luma)), 0.15);
      #else
      colour = 3. * mix(hot, vec3(dot(hot, luma)), 0.15);
      #endif
      strength = (gas.a > vMotion.y ? gas.a : 0.) * spriteDepthFade(20.);
      return;
    }
    if (kind == -0.5) {
      vec3 texel = texture2D(centerAtlas, vFireUv).rgb;
      float alpha = clamp(dot(texel, vec3(0.299, 0.587, 0.114)), 0., 1.);
      float ramp = dot(sRGBTransferOETF(vec4(texel * alpha, 1.)).rgb, luma);
      vec3 hot = texel * particleTint * mix(vec3(1.), fireGradient(ramp, true), 0.5);
      #ifdef EFFECTS_BLOOM
      colour = 2. * mix(hot, vec3(dot(hot, luma)), 0.2);
      #else
      colour = 3. * mix(hot, vec3(dot(hot, luma)), 0.3);
      #endif
      strength = alpha * spriteDepthFade(30.);
      return;
    }
    #endif
    bool center = kind < -0.5;
    vec4 texel = center ? texture2D(centerAtlas, vFireUv) : texture2D(fireAtlas, vFireUv);
    // The default RGBA lookup reads gamma-space premultiplied luminance.
    float luminance = dot(sRGBTransferOETF(vec4(texel.rgb * texel.a, 1.0)).rgb, luma);
    vec3 tint = fireGradient(luminance, false);
    #ifdef INCENDIARY_FIRE
    if (center) {
      vec3 ramp = mix(vec3(0.), vec3(32., 203., 183.), clamp(luminance / 0.400517, 0., 1.));
      ramp = mix(ramp, vec3(222., 199., 109.), clamp((luminance - 0.400517) / (0.751938 - 0.400517), 0., 1.));
      ramp = mix(ramp, vec3(255., 255., 189.), clamp((luminance - 0.751938) / (1. - 0.751938), 0., 1.));
      tint = sRGBTransferEOTF(vec4(ramp / 255., 1.)).rgb;
    }
    #endif
    vec3 fire = particleTint * texel.rgb * mix(vec3(1.0), tint, 0.5);
    #ifdef INCENDIARY_FIRE
    float emission = 3.0;
    #else
    // Apply a calibrated scale to each emitter's authored direct/bloom pair.
    float emission = center ? 3.4 : 0.6;
    #endif
    float desaturation = 0.1;
    #ifdef EFFECTS_BLOOM
      #ifdef INCENDIARY_FIRE
      emission = 3.0;
      desaturation = center ? 0.15 : 0.1;
      #else
      emission = center ? 4.25 : 0.6;
      #endif
    #endif
    colour = emission * mix(fire, vec3(dot(fire, luma)), desaturation);
    #ifdef INCENDIARY_FIRE
    strength = clamp(dot(texel.rgb, vec3(0.299, 0.587, 0.114)), 0., 1.) * spriteDepthFade(10.);
    #else
    strength = texel.a * mix(1.0, texel.a, 0.5) * spriteDepthFade(10.0);
    #endif
  }
}
`;

export const INFERNO_MAX_SITES = 64;

export const INFERNO_VERTEX = `
precision highp float;
uniform mat4 modelViewMatrix;
uniform mat4 projectionMatrix;
in vec3 position;
out vec4 projected;
void main() {
  gl_Position = projected = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
}
`;

// inferno_pc_50_ps 0-0 and its Vulkan counterpart. Each mesh covers one
// inferno, so the native screen-tile bit masks reduce to the submitted sites.
export const INFERNO_FRAGMENT = `
precision highp float;
uniform highp sampler2D sceneDepth;
uniform highp sampler3D noiseVolume;
uniform mat4 inverseViewProjection;
uniform vec4 sites[${INFERNO_MAX_SITES}];
uniform int siteCount;
uniform float fireAge;
uniform vec3 tint;
uniform float strength;
in vec4 projected;
out vec4 color;

float smoothRange(float lo, float hi, float x) {
  float t = clamp((x - lo) / (hi - lo), 0.0, 1.0);
  return t * t * (3.0 - 2.0 * t);
}

void main() {
  vec2 ndc = projected.xy / projected.w;
  float depth = texture(sceneDepth, ndc * 0.5 + 0.5).r;
  if (depth >= 1.0) discard;
  vec4 world = inverseViewProjection * vec4(ndc, depth * 2.0 - 1.0, 1.0);
  vec3 receiver = world.xyz / world.w;
  float fieldAlpha = 0.0;
  for (int i = 0; i < siteCount; ++i) {
    vec3 delta = receiver - sites[i].xyz;
    delta.y *= 2.0;
    float siteAge = fireAge - sites[i].w;
    float distanceToField = length(delta) - siteAge;
    if (distanceToField >= 100.0) continue;
    float weight = smoothRange(100.0, 50.0, distanceToField) *
      smoothRange(0.0, 1.0, siteAge) * smoothRange(6.5, 5.5, sites[i].w);
    fieldAlpha = max(fieldAlpha, weight);
  }
  fieldAlpha *= smoothRange(0.0, 0.5, fireAge);
  if (fieldAlpha > 0.0) {
    vec3 noisePosition = vec3(receiver.x, -receiver.z, receiver.y);
    noisePosition.z += 100.0 * smoothRange(7.0, 0.0, fireAge);
    vec2 noise = textureLod(noiseVolume, noisePosition * 0.007, 0.0).rg;
    fieldAlpha = clamp((noise.y + fieldAlpha) * fieldAlpha, 0.0, 1.0) * (0.85 + noise.x * 0.1);
  }
  fieldAlpha *= smoothRange(20.0, 6.0, fireAge);
  if (fieldAlpha < 0.0001) discard;
  color = vec4(tint, fieldAlpha) * strength;
}
`;
