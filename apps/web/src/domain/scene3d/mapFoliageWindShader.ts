// csgo_foliage_vulkan_60_vs 8-0 (sway/flutter) and 10-0 (two noise layers).
// COLOR drives the motion masks and pixel response. The authored volume is
// linear, wraps in all three axes and is sampled in Source world coordinates.
export const FOLIAGE_WIND = `
#if (defined(MAP_FOLIAGE_WIND) || defined(MAP_FOLIAGE_VERTEX_LIGHTING)) && !defined(MAP_BLEND_HEIGHT)
  attribute vec4 mapColor;
#endif
#ifdef MAP_FOLIAGE_VERTEX_LIGHTING
  varying vec2 vFoliageHeightAlpha;
#endif
#ifdef MAP_FOLIAGE_WIND
  uniform highp sampler3D foliageWindNoise;
  uniform float mapMaterialTime;
  uniform vec3 foliageWindDirection;
  uniform float foliageWindStrength;
  vec3 signedWindNoise(vec3 p) {
    return textureLod(foliageWindNoise, p, 0.0).rgb * 2.0 - 1.0;
  }
  #ifdef MAP_FOLIAGE_SWAY
    uniform vec4 foliageSway;
    uniform vec4 foliageFlutter;
    vec3 foliageOffset(vec3 source, vec4 paint) {
      float height = 2.0 * paint.y - 1.0;
      vec3 swayUv = (source + height * vec3(100.0, 0.0, 50.0))
        * vec3(0.00075, 0.00075, 0.00005) * foliageSway.z
        + vec3(-0.3, 0.0, -0.03) * foliageSway.y * mapMaterialTime;
      float mask = textureLod(foliageWindNoise, swayUv * vec3(0.4, 0.4, 0.125), 0.0).z;
      mask = clamp(mask * mask * 1.5, 0.0, 1.0);
      vec2 noise = signedWindNoise(swayUv).xy;
      vec3 swayDirection = vec3(noise, noise.y * 0.5) * 0.5;
      vec3 sway = (swayDirection * mask + foliageWindDirection) * pow(paint.x, foliageSway.w)
        * foliageWindStrength * (150.0 * foliageSway.x) * mask;
      vec3 flutterUv = (source + height * vec3(10.0, 5.0, 5.0))
        * vec3(0.0025, 0.0025, 0.0005) * foliageFlutter.z
        + vec3(-0.35, 0.0, 0.1) * foliageFlutter.y * mapMaterialTime;
      vec3 flutter = signedWindNoise(flutterUv) * (foliageWindDirection + swayDirection)
        * foliageWindStrength * (25.0 * foliageFlutter.x) * pow(paint.z, foliageFlutter.w);
      return sway + flutter - vec3(0.0, 0.0, 0.314 * (length(sway.xy) + length(flutter.xy)));
    }
  #else
    uniform vec3 foliageNoiseScales[2];
    uniform vec3 foliageNoiseSpeeds[2];
    uniform vec4 foliageNoiseShape;
    vec3 foliageNoiseOffset(vec3 source, vec3 scale, vec3 speed, float strength, float mask) {
      vec3 noise = signedWindNoise(source * scale * 0.001 + speed * mapMaterialTime);
      #ifdef MAP_FOLIAGE_ENV_WIND
        noise *= mix(0.33, 1.0, dot(noise, foliageWindDirection)) * foliageWindStrength;
      #endif
      return noise * strength * mask;
    }
    vec3 foliageOffset(vec3 source, vec4 paint) {
      return foliageNoiseOffset(source, foliageNoiseScales[0], foliageNoiseSpeeds[0],
        foliageNoiseShape.x, pow(paint.x, foliageNoiseShape.y))
        + foliageNoiseOffset(source, foliageNoiseScales[1], foliageNoiseSpeeds[1],
        foliageNoiseShape.z, pow(paint.z, foliageNoiseShape.w));
    }
  #endif
#endif
`;
