/** Native Source 2 ground-fire sprite passes. All colours below the transfer function are linear. */
export const GROUND_FIRE_SHADER = `
uniform sampler2D fireAtlas;
uniform sampler2D outlineAtlas;
uniform sampler2D centerAtlas;
varying vec2 vFireUv;
varying vec4 vFireBounds;
// Colour lookup from the primary molotov_groundfire_main_fancy sprite renderer.
vec3 fireGradient(float x) {
  vec3 color = vec3(0.0);
  color = mix(color, vec3(128., 10., 10.), clamp(x / 0.064599, 0., 1.));
  color = mix(color, vec3(167., 55., 46.), clamp((x - 0.064599) / (0.170543 - 0.064599), 0., 1.));
  color = mix(color, vec3(210., 92., 29.), clamp((x - 0.170543) / (0.258398 - 0.170543), 0., 1.));
  color = mix(color, vec3(210., 146., 97.), clamp((x - 0.258398) / (0.839793 - 0.258398), 0., 1.));
  color = mix(color, vec3(255., 235., 201.), clamp((x - 0.839793) / (0.945736 - 0.839793), 0., 1.));
  color = mix(color, vec3(255., 241., 218.), clamp((x - 0.945736) / (0.953488 - 0.945736), 0., 1.));
  color = mix(color, vec3(255.), clamp((x - 0.953488) / (1. - 0.953488), 0., 1.));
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
  if (kind < -1.5) {
    vec4 texel = texture2D(outlineAtlas, vFireUv);
    #ifdef INCENDIARY_FIRE
    // The HDR sheet stores its coverage in RGB luminance (RGBA_RGBALPHA).
    texel.a = clamp(dot(texel.rgb, vec3(0.299, 0.587, 0.114)), 0., 1.);
    #endif
    float ramp = dot(sRGBTransferOETF(vec4(texel.rgb * texel.a, 1.)).rgb, luma);
    #ifdef INCENDIARY_FIRE
    vec3 mapped = outlineGradient(ramp);
    colour = 1.25 * mix(mapped, vec3(dot(mapped, luma)), 0.15);
    strength = texel.a * spriteDepthFade(3.);
    #else
    // Approximate the outline's lower-resolution additive bloom using samples
    // inside this packed frame. Blur emission before applying scene-depth fade.
    vec2 spread = (vFireBounds.zw - vFireBounds.xy) * 0.035;
    vec2 halfTexel = min(vec2(0.5) / vec2(textureSize(outlineAtlas, 0)), (vFireBounds.zw - vFireBounds.xy) * 0.5);
    vec2 lo = vFireBounds.xy + halfTexel, hi = vFireBounds.zw - halfTexel;
    vec4 bloom = 0.25 * (
        texture2D(outlineAtlas, clamp(vFireUv + spread, lo, hi))
      + texture2D(outlineAtlas, clamp(vFireUv - spread, lo, hi))
      + texture2D(outlineAtlas, clamp(vFireUv + vec2(spread.x, -spread.y), lo, hi))
      + texture2D(outlineAtlas, clamp(vFireUv + vec2(-spread.x, spread.y), lo, hi)));
    float softRamp = dot(sRGBTransferOETF(vec4(bloom.rgb * bloom.a, 1.)).rgb, luma);
    vec3 direct = 6. * texel.rgb * outlineGradient(ramp);
    colour = (direct + 3. * bloom.rgb * outlineGradient(softRamp)) * particleTint;
    strength = min(1., 2. * mix(texel.a * texel.a, bloom.a, 0.35)) * spriteDepthFade(3.);
    #endif
  } else {
    bool center = kind < -0.5;
    vec4 texel = center ? texture2D(centerAtlas, vFireUv) : texture2D(fireAtlas, vFireUv);
    // The default RGBA lookup reads gamma-space premultiplied luminance.
    float luminance = dot(sRGBTransferOETF(vec4(texel.rgb * texel.a, 1.0)).rgb, luma);
    vec3 tint = fireGradient(luminance);
    #ifdef INCENDIARY_FIRE
    if (center) {
      vec3 ramp = mix(vec3(0.), vec3(32., 203., 183.), clamp(luminance / 0.400517, 0., 1.));
      ramp = mix(ramp, vec3(222., 199., 109.), clamp((luminance - 0.400517) / (0.751938 - 0.400517), 0., 1.));
      ramp = mix(ramp, vec3(255., 255., 189.), clamp((luminance - 0.751938) / (1. - 0.751938), 0., 1.));
      tint = sRGBTransferEOTF(vec4(ramp / 255., 1.)).rgb;
    }
    #endif
    vec3 fire = particleTint * texel.rgb * mix(vec3(1.0), tint, 0.5);
    colour = (center ? 8.0 : 4.0) * mix(fire, vec3(dot(fire, luma)), 0.1);
    strength = texel.a * mix(1.0, texel.a, 0.5) * spriteDepthFade(10.0);
  }
}
`;
