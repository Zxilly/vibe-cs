/** CS2 1.42.0.1 csgo_glass 0-4, Vulkan transmission path and PC output W (558–612). */
export const MAP_GLASS_GLSL = /* glsl */ `
float glassFresnel(float noV) {
  return mix(0.04, 1.0, pow(1.0 - max(noV, 0.0), 5.0));
}

vec4 glassTransmission(vec3 tint, float noV, float geometricNoV, float opacity) {
  float transmittedCosine = sqrt(1.0 - (4.0 / 9.0) * (1.0 - geometricNoV * geometricNoV));
  float exponent = 1.0 / max(0.01, transmittedCosine);
  vec3 transmitted = (1.0 - glassFresnel(noV)) * pow(tint, vec3(exponent)) * (1.0 - opacity);
  return vec4(transmitted, dot(vec3(0.2125, 0.7154, 0.0721), transmitted));
}

vec3 glassAdditiveTint(vec3 tint, vec3 transmitted, float opacity, vec3 litSurface) {
  return (transmitted * opacity) * litSurface * pow(tint, vec3(1.6));
}
`;
