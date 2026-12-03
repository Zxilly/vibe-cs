import { Matrix3 } from 'three';

/** Three world vectors to the Source cube, including the authored sky yaw. */
export function mapFogWorldToCube(yawDegrees: number, materialTurns: number): Matrix3 {
  const angle = yawDegrees * Math.PI / 180 - materialTurns * 2 * Math.PI;
  const c = Math.cos(angle), s = Math.sin(angle);
  return new Matrix3().set(c, 0, -s, -s, 0, -c, 0, 1, 0);
}

/** RGB in-scattering and A transmittance, in Three world space. */
export const MAP_FOG_GLSL = `
#ifndef VMSC_FOG_GLSL
#define VMSC_FOG_GLSL
uniform vec4 mapGradientFog;
uniform vec3 mapGradientFogHeight;
uniform vec3 mapGradientFogColor;
uniform vec3 mapCubemapFog;
uniform float mapCubemapFogAlpha;
uniform vec3 mapCubemapFogHeight;
uniform float mapCubemapFogLod;
uniform mat3 mapFogWorldToCube;
uniform vec3 mapFogCubeIntensity;
uniform float mapFogCubeMaxLod;
#if defined(MAP_FOG_OWN_CUBE) || defined(PLAYER_ACTOR)
  uniform samplerCube mapFogCube;
  #define FOG_CUBE mapFogCube
#else
  #define FOG_CUBE skyCube
#endif
uniform vec3 mapFogWorldOrigin;
uniform float mapFogWorldScale;

float mapFogHeightAmount(vec3 height, float altitude) {
  return height.z > 0.0 ? clamp(pow(max(height.x + height.y * altitude, 0.0), height.z), 0.0, 1.0) : 1.0;
}

vec4 mapFogTransfer(vec3 worldPos, vec3 eye) {
  vec3 ray = worldPos - eye;
  float distance = length(ray) * mapFogWorldScale;
  float altitude = worldPos.y * mapFogWorldScale + mapFogWorldOrigin.y;
  float gradient = 0.0;
  if (mapGradientFog.z > 0.0) {
    float t = clamp(mapGradientFog.x + mapGradientFog.y * distance, 0.0, 1.0);
    gradient = pow(t, mapGradientFog.w) * mapFogHeightAmount(mapGradientFogHeight, altitude) * mapGradientFog.z;
  }
  vec3 scatter = mapGradientFogColor * gradient;
  float transmittance = 1.0 - gradient;
  // Water 5c-2, cross output 1601–1629. The mip uses raw distance × height.
  float distanceInput = mapCubemapFog.x + mapCubemapFog.y * distance;
  if (mapCubemapFogAlpha > 0.0 && distanceInput > 0.0 && distance > 0.0) {
    float heightAmount = mapFogHeightAmount(mapCubemapFogHeight, altitude);
    if (heightAmount > 0.0) {
      float rawAmount = clamp(pow(distanceInput, mapCubemapFog.z), 0.0, 1.0) * heightAmount;
      float opacity = rawAmount * mapCubemapFogAlpha;
      float lod = mapFogCubeMaxLod * clamp(1.0 - rawAmount * mapCubemapFogLod, 0.0, 1.0);
      vec3 direction = normalize(mapFogWorldToCube * ray);
      scatter = mix(scatter, textureLod(FOG_CUBE, direction, lod).rgb * mapFogCubeIntensity, opacity);
      transmittance *= 1.0 - opacity;
    }
  }
  return vec4(scatter, transmittance);
}

vec3 applyMapFog(vec3 radiance, vec3 worldPos, vec3 eye) {
  vec4 fog = mapFogTransfer(worldPos, eye);
  return radiance * fog.a + fog.rgb;
}
#undef FOG_CUBE
#endif
`;
