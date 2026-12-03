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

#ifdef INCENDIARY_FIRE
vec3 incendiaryChroma(vec3 colour, vec3 tint, float amount) {
  const vec3 luma = vec3(0.2125, 0.7154, 0.0721);
  float level = dot(colour, luma);
  vec3 warm = tint * level / dot(tint, luma);
  return mix(colour, warm, amount);
}
#endif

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
    vec3 mapped = outlineGradient(ramp);
    // Only the low-density edge of the exposed trail keeps the cyan lookup.
    float rim = smoothstep(0.4, 0.65, abs(vCorner.x)) * (1. - smoothstep(0.36, 0.54, texel.a));
    mapped = incendiaryChroma(mapped, vec3(1., 0.58, 0.24), 0.7 * (1. - rim));
    #ifdef EFFECTS_BLOOM
    colour = mix(mapped, vec3(dot(mapped, luma)), 0.15);
    #else
    colour = 1.25 * mix(mapped, vec3(dot(mapped, luma)), 0.15);
    #endif
    float tail = kind == -1.75 ? mix(0.5, 1., vCorner.y * 0.5 + 0.5) : 1.;
    strength = tail * texel.a * spriteDepthFade(3.);
    #else
    // Keep bright trail cores warm. In the low-coverage part of the BC3
    // lookup, mix toward the violet stops at constant linear luminance.
    vec3 mapped = texel.rgb * outlineGradient(ramp) * particleTint;
    vec3 cool = outlineGradient(clamp(ramp, 0.32, 0.49));
    float support = smoothstep(0.08, 0.23, ramp) * (1. - smoothstep(0.52, 0.77, ramp));
    cool *= dot(mapped, luma) / max(0.0001, dot(cool, luma));
    mapped = mix(mapped, cool, 0.4 * support * vMotion.z * particleTint.b);
    vec3 warmCore = vec3(1., 0.8, 0.59);
    warmCore *= dot(mapped, luma) / dot(warmCore, luma);
    mapped = mix(mapped, warmCore, 0.7 * smoothstep(0.35, 0.70, texel.a));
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
    colour = incendiaryChroma(colour, vec3(1., 0.58, 0.28), kind == -1. ? 0.3 : 1.);
    strength = clamp(dot(texel.rgb, vec3(0.299, 0.587, 0.114)), 0., 1.) * spriteDepthFade(10.);
    #else
    strength = texel.a * mix(1.0, texel.a, 0.5) * spriteDepthFade(10.0);
    #endif
  }
}
`;
