import { Vector4, type Texture } from 'three';

import type { MapLayer, MapTexture, MapWetness, MapWetWeather } from '../../data/mapSceneBinary';
import type { Uniforms } from './mapSceneMaterials';

type Defines = Record<string, string | number>;

/** Matching height maps can share one sampler without transcoding or changing their UVs. */
export function heightArrayLayers(layers: readonly MapLayer[], textures: readonly MapTexture[]): readonly number[] {
  const groups = new Map<string, number[]>();
  for (const [index, { height }] of layers.entries()) {
    const texture = textures[height]!;
    if (texture?.encoding !== 'bc7') continue;
    const key = texture.mips.map(({ width, height }) => `${width}x${height}`).join('/');
    const group = groups.get(key);
    if (group) group.push(index);
    else groups.set(key, [index]);
  }
  return [...groups.values()].find((group) => group.length > 1) ?? [];
}

export function bindBorderRoughness(layers: readonly MapLayer[], defines: Defines): Uniforms {
  const borders = [layers[1]?.borderRoughness, layers[2]?.borderRoughness];
  if (!borders.some(Boolean)) return {};
  defines['MAP_BORDER_ROUGHNESS'] = '';
  return {
    borderShape: { value: new Float32Array(borders.flatMap((border) =>
      border ? [border.roughness, border.spread, border.softness, border.offset] : [0, 0, 0, 0])) },
    borderLayer: { value: new Float32Array(borders.flatMap((border) =>
      border ? [...border.layerAmount, Number(border.tintMask), 1] : [0, 0, 0, 0])) },
  };
}

export function bindWetness(
  wetness: MapWetness | null | undefined,
  weather: MapWetWeather | null | undefined,
  texture: (index: number, srgb: boolean) => Texture,
  defines: Defines,
  surfaceUniforms: Uniforms,
): Uniforms {
  if (!wetness || (weather?.coverage ?? 1) <= 0 || (weather?.drying ?? 0) >= 1) return {};
  defines['MAP_WETNESS'] = '';
  defines['MAP_PAINT'] = '';
  const height = wetness.height;
  const heightUniforms: Uniforms = {};
  if (height !== null) {
    const value = texture(height.texture, false);
    const shared = Object.keys(surfaceUniforms).find((name) => surfaceUniforms[name]!.value === value);
    defines['MAP_WET_HEIGHT'] = height.uvSet;
    if (shared === undefined) heightUniforms['wetHeightMap'] = { value };
    else defines['MAP_WET_HEIGHT_SHARED'] = shared;
    if (height.uvSet === 0) defines['MAP_SURFACE_PROJECTED'] = '';
    heightUniforms['wetHeightUv'] = { value: height.uv };
    heightUniforms['wetHeightBand'] = { value: [height.scale, height.zero] };
  }
  return {
    ...heightUniforms,
    wetWaves: { value: texture(wetness.waves, false) },
    wetWeather: { value: new Vector4(weather?.coverage ?? 1, weather?.drying ?? 0, weather?.rain ?? 1, weather?.ripples ?? 1) },
    wetWindDirection: { value: weather?.direction ?? 0 },
    wetDarkening: { value: wetness.darkening },
    wetSediment: { value: new Vector4(...wetness.sedimentTint, wetness.sedimentOpacity) },
    wetPuddle: { value: new Vector4(wetness.puddleHeight, wetness.puddleStrength, wetness.puddleSoftness, wetness.puddleRoughness) },
    wetEdge: { value: new Vector4(wetness.edgeSpread, wetness.edgeSoftness, wetness.edgeStrength, wetness.sheenStrength) },
    // The VFX material expression resolves the authored sediment height before the pixel shader.
    wetHeightShape: { value: new Vector4(wetness.horizontalTolerance, wetness.underlyingHeightInfluence,
      Math.fround(wetness.sedimentHeight) * 2 - 1, wetness.adjustHeight ? 1 : 0) },
    wetAnimation: { value: [wetness.rainStrength, wetness.rippleStrength] },
    wetVerticalPuddles: { value: wetness.verticalPuddles },
  };
}

// Port of ValveResourceFormat's common/wetness.slang (MIT, see public/licenses).
// Positions, flow directions and impact cells are evaluated in Source units, Z up.
export const MAP_WETNESS_GLSL = `
#ifdef MAP_WETNESS
#ifdef MAP_WET_WAVES_PACKED
  uniform ivec3 wetWavesRegion;
  vec4 wetWaveTexel(ivec2 p) {
    return mapIblEntry(wetWavesRegion.x + p.y * wetWavesRegion.y + p.x);
  }
  vec4 sampleWetWaves(vec2 uv) {
    ivec2 size = wetWavesRegion.yz;
    vec2 p = fract(uv) * vec2(size) - 0.5;
    ivec2 a = (ivec2(floor(p)) + size) % size;
    ivec2 b = (a + 1) % size;
    vec2 f = fract(p);
    return mix(mix(wetWaveTexel(a), wetWaveTexel(ivec2(b.x, a.y)), f.x),
      mix(wetWaveTexel(ivec2(a.x, b.y)), wetWaveTexel(b), f.x), f.y);
  }
#else
  uniform sampler2D wetWaves;
  vec4 sampleWetWaves(vec2 uv) { return texture2D(wetWaves, uv); }
#endif
uniform vec4 wetWeather;
uniform float wetWindDirection;
uniform vec3 wetDarkening;
uniform vec4 wetSediment;
uniform vec4 wetPuddle;
uniform vec4 wetEdge;
uniform vec4 wetHeightShape;
uniform vec2 wetAnimation;
uniform bool wetVerticalPuddles;

float wetHeight = 0.5;
float wetDarkeningStrength = 1.0;

float wetSat(float x) { return clamp(x, 0.0, 1.0); }

float wetLayerHeight(float raw, vec2 band) {
  #ifdef MAP_NEW_BLENDING
    return (raw - band.y) * band.x * wetHeightShape.y + 0.5;
  #else
    return wetHeightShape.w > 0.0 ? max(0.0, (raw + 0.5 - band.y) * band.x) : raw;
  #endif
}

vec2 wetRipples(vec3 pos, vec3 face, float paint, float strength, out float roughness, out float foam) {
  float angle = wetWindDirection * 6.28318530718;
  vec2 flow = normalize(vec2(-1.0, 0.2));
  flow = mat2(cos(angle), sin(angle), -sin(angle), cos(angle)) * flow;
  vec3 side = -cross(vec3(flow, 0.0), face);
  float across = dot(pos, side);
  float dry = 1.0 - paint;
  vec2 phase = dot(pos.xy, flow) + vec2(0.1, -0.1) * across + vec2(8.0, 5.0) * pos.z - 80.0 * dry * dry;
  vec2 coarseUv = vec2(phase.x, across) * vec2(0.02, 0.011);
  vec3 coarseTexel = sampleWetWaves(coarseUv + vec2(0.2 * mapMaterialTime, 0.0)).xyz;
  vec2 coarse = coarseTexel.xy * 2.0 - 1.0;
  float coarseBlur = wetSat(length(fwidth(coarseUv)) * 10.0);
  vec2 fineUv = vec2(phase.y, across) * vec2(0.036, 0.0162) + coarse * 0.05;
  vec3 fineTexel = sampleWetWaves(fineUv + vec2(0.15 * mapMaterialTime, 0.0)).xyz;
  vec2 fine = fineTexel.xy * 2.0 - 1.0;
  float fineBlur = wetSat(length(fwidth(fineUv)) * 10.0);
  roughness = strength * 0.04 * (coarseBlur + fineBlur);
  foam = paint * (coarseTexel.z + fineTexel.z);
  vec2 offset = coarse * vec2(0.1, 0.05) * mix(1.0, 0.3, coarseBlur)
    + fine * vec2(0.052, 0.026) * mix(1.0, 0.3, fineBlur);
  return vec2(dot(flow, offset), dot(side.xy, offset)) * (paint * strength);
}

vec3 wetRainLayer(vec2 base, float height, float puddle, float strength, mat2 rotation, float scale, float time) {
  float strengthSq = strength * strength;
  vec2 uv = (rotation * base) * scale + time * 0.02;
  vec2 cell = rotation * (fract(uv) * 2.0 - 1.0);
  float radius = length(cell);
  float ring = wetSat(1.0 - radius * mix(3.0, 1.0, puddle));
  float core = wetSat(1.0 - radius * 6.0);
  vec2 index = floor(fract(uv * 0.1) * 10.0);
  float phase = time + (index.x + index.y * (0.2 + index.x)) * 8.0;
  float pulse = wetSat((sin((ring * mix(1.0, 4.0, puddle) + phase) * strength)
    - (1.0 - 0.2 * strengthSq * mix(0.25, 1.0, puddle))) * 2.0) * ring / strengthSq;
  vec2 wave = cell / max(radius, 1e-5) * cos(mix(1.0, ring * 40.0 + mapMaterialTime * 65.0, puddle));
  float sparkle = wetSat((sin((core + phase + 4.0 + sin(height * 60.0) * 0.25) * strength)
    - (1.0 - strengthSq * 0.02)) * 2.0) * core * 28.0 / strengthSq;
  return vec3(-wave * (ring * ring * mix(2.0, 0.25, wetSat(fwidth(ring) * 20.0)) * pulse * mix(16.0, 2.0, puddle)), sparkle);
}

vec3 wetRain(vec3 pos, float height, float puddle, float strength) {
  vec2 base = pos.xy * 0.12;
  float time = mapMaterialTime * 6.5;
  return wetRainLayer(base, height, puddle, strength, mat2(0.9713, -0.2377, 0.2377, 0.9713), 0.6, time)
    + wetRainLayer(base, height, puddle, strength, mat2(0.7518, -0.6594, 0.6594, 0.7518), 0.6661, time + 0.3167)
    + wetRainLayer(base, height, puddle, strength, mat2(0.3624, -0.9320, 0.9320, 0.3624), 0.7322, time + 0.6334);
}

float applyMapWetness(vec3 face, inout vec3 albedo, inout vec3 normal, out vec3 ambientNormal, out float scattering,
  inout float roughness, inout float ao, inout float reflectance) {
  ambientNormal = normal;
  scattering = 0.0;
  float paint = vPaint.z;
  #ifndef MAP_NEW_BLENDING
    if (wetPuddle.y + wetEdge.w <= 0.0) return 0.0;
  #endif

  vec3 pos = vSourcePosition;
  vec3 sourceFace = vec3(face.x, -face.z, face.y);
  float horizon = 32.0;
  #ifdef MAP_NEW_BLENDING
    horizon = wetHeightShape.x;
  #endif
  float up = pow(max(sourceFace.z, 0.0), horizon);
  float drying = wetSat(wetWeather.y * 2.0);
  float coverage = min(min(paint, wetSat(wetWeather.x)), 1.0 - wetSat(wetWeather.y - 0.5) * 2.0);
  float overflow = wetSat(coverage - 0.75);
  float level = coverage + 4.0 * overflow * overflow;
  float fade = wetSat(level * 20.0);
  float mottle = sampleWetWaves(pos.xy * 0.006).a;
  float sheen = wetSat(level * 2.0 - mix(0.5, mottle, wetSat(up * 20.0)) * 0.5 - wetHeight * 0.5 + 0.25)
    * wetEdge.w * fade;

  vec3 waterNormal = vec3(0.0, 0.0, 1.0);
  float puddle, amount, edge, sediment, normalMix;
  float depth;
  #ifdef MAP_NEW_BLENDING
    depth = coverage - wetHeight - 0.65 + wetPuddle.x;
    puddle = wetSat(depth / max(wetPuddle.z, 1e-4) + 0.5) * up * fade;
    edge = wetSat((depth + wetEdge.x) / max(wetEdge.y, 1e-4) + 0.5) * wetEdge.z * fade;
    amount = max(max(sheen * (1.0 - drying), puddle), edge);
    sediment = puddle * wetSat(depth * puddle * wetSediment.a * 12.0);
    normalMix = puddle;
  #else
    float puddleLevel = max(0.0, level * (wetVerticalPuddles ? 1.0 : up) - wetEdge.x);
    if (wetVerticalPuddles) waterNormal = sourceFace;
    float softness = max(0.001, wetPuddle.z);
    puddle = (1.0 - smoothstep(puddleLevel - (max(vPaint.w, 0.001) + 2.0 * softness), puddleLevel + softness, wetHeight)) * fade;
    edge = max((1.0 - smoothstep(level * 0.8 - wetEdge.x, coverage, wetHeight)) * wetEdge.z * fade, puddle) * wetPuddle.y;
    depth = coverage - 1.0 - wetHeight;
    sediment = wetSat(depth + wetHeightShape.z) * wetSediment.a * puddle;
    sheen = wetSat(sheen + puddle);
    amount = max(sheen * (1.0 - drying), edge);
    normalMix = wetSat(puddle * wetPuddle.y * 4.0);
  #endif

  float rainStrength = wetAnimation.x * wetWeather.z * wetWeather.z;
  float rippleStrength = wetAnimation.y * wetWeather.w;
  float rippleRoughness = 0.0;
  float foam = 0.0;
  float sparkle = 0.0;
  #ifdef MAP_NEW_BLENDING
    float animated = float(amount > 0.5);
    float rippling = animated * float(puddle > 0.0);
  #else
    float animated = float(sheen > 0.5);
    float rippling = animated;
  #endif
  if (rippleStrength > 0.0) {
    waterNormal.xy += wetRipples(pos, sourceFace, paint, rippleStrength, rippleRoughness, foam) * (up * rippling);
    rippleRoughness *= rippling;
    foam *= up * rippleStrength * rippling;
  }
  if (rainStrength > 0.0) {
    vec3 impact = wetRain(pos, wetHeight, puddle, rainStrength) * (up * animated);
    waterNormal.xy += impact.xy;
    sparkle = impact.z;
  }
  waterNormal = normalize(vec3(waterNormal.x, waterNormal.z, -waterNormal.y));
  vec3 wetNormal = normalize(mix(normal, waterNormal, normalMix));
  float aliasing = length(fwidth(wetNormal)) * 0.5;
  if (paint <= 0.0) return 0.0;

  vec3 dryColor = max(albedo, vec3(0.0));
  vec3 darkened = mix(albedo, pow(dryColor, vec3(1.3)) * 0.8,
    clamp(pow(dryColor, vec3(0.25)) * (amount * roughness * 8.0), 0.0, 1.0) * wetDarkeningStrength);
  #ifdef MAP_NEW_BLENDING
    albedo = mix(darkened * mix(1.0, ao, puddle), wetSediment.rgb, sediment);
    ao = mix(ao, 1.0, puddle);
    float smoothAmount = max(puddle, (1.0 - roughness * roughness) * amount);
  #else
    vec3 pooled = darkened * mix(1.0, 0.5, wetSat(puddle * 1.5)) * mix(1.0, ao, edge) * mix(1.0, 1.0 - depth, sediment);
    sediment *= edge;
    albedo = mix(pooled, wetSediment.rgb, sediment);
    ao = mix(ao, 1.0, edge);
    float smoothAmount = amount;
  #endif
  albedo = albedo * (1.0 + sparkle) + sparkle * 0.1;
  roughness = wetSat(mix(roughness, wetPuddle.w, smoothAmount) + rippleRoughness + aliasing);
  reflectance = mix(reflectance, 0.035, amount);
  ambientNormal = normalize(mix(normal, waterNormal, sediment));
  normal = wetNormal;
  scattering = puddle * (0.2 + 0.15 * foam * foam * foam);
  #ifndef MAP_NEW_BLENDING
    scattering *= wetPuddle.y;
  #endif
  return amount;
}
#endif
`;

// The shipped environment pixel shaders use the puddle normal for the water
// lobe and the ambient surface normal for the light that reaches the ground.
export const MAP_PUDDLE_DIFFUSE_GLSL = `
float mapPuddleDiffuse(vec3 ambientNormal, vec3 wetNormal, vec3 light, float scattering) {
  float diffuse = max(dot(ambientNormal, light), 0.0);
  if (scattering <= 0.0) return diffuse;
  float noL = dot(wetNormal, light);
  float amount = clamp(scattering, 0.0, 1.0);
  float grazing = 1.0 - clamp(noL, 0.0, 1.0);
  float rim = grazing * grazing;
  float transmission = clamp(mix(dot(mix(ambientNormal, wetNormal, 10.0), light), 1.0, amount), 0.0, 1.0);
  float water = (0.5 + diffuse * 0.5 + rim * rim) * clamp((noL + 0.2) * 4.0, 0.0, 1.0) * transmission;
  return mix(diffuse, water, amount);
}
`;

// The seam bands follow VRF's common/surface_height_blend.slang (MIT).
export const MAP_BORDER_ROUGHNESS_GLSL = `
#ifdef MAP_BORDER_ROUGHNESS
uniform vec4 borderShape[2];
uniform vec4 borderLayer[2];
vec2 borderAmount2 = vec2(0.0);
vec2 borderAmount3 = vec2(0.0);

float borderPaint(float paint, float scale) {
  return clamp(paint * scale, 0.0, 1.0) * clamp((1.0 - paint) * scale, 0.0, 1.0);
}

vec2 mapOldBorder(int layer, float paint, vec3 below, vec3 above, float softness, float mask, float tint) {
  if (borderLayer[layer].w == 0.0) return vec2(0.0);
  vec4 shape = borderShape[layer];
  float transition = borderPaint(paint, 10.0);
  float lower = below.x * (below.y + shape.z) + below.z;
  float upper = above.x * (above.y - shape.z) + above.z - shape.z;
  float upperGrown = upper + (shape.y + shape.w) * transition;
  float lowerGrown = lower + (shape.y - shape.w) * transition;
  float width = softness + shape.z;
  vec2 upperOverlap = max(vec2(lower, upperGrown) - max(lower, upperGrown) + width, 0.0);
  vec2 lowerOverlap = max(vec2(lowerGrown, upper) - max(lowerGrown, upper) + width, 0.0);
  float amount = upperOverlap.y / (dot(upperOverlap, vec2(1.0)) + 0.001)
    * (lowerOverlap.x + 0.001) / (dot(lowerOverlap, vec2(1.0)) + 0.001);
  return amount * clamp(borderLayer[layer].xy * mask * 2.0, 0.0, 1.0) * mix(1.0, tint, borderLayer[layer].z);
}

vec2 mapNewBorder(int layer, float paint, float difference, float heightScale, float softness, float weight, float mask, float tint) {
  vec4 shape = borderShape[layer];
  if (shape.y <= 0.0) return vec2(0.0);
  float transition = borderPaint(paint, 5.0);
  float spread = shape.y * (0.5 + 0.5 * heightScale) * transition;
  float width = softness + shape.z;
  float band = (1.0 - smoothstep(spread - width, spread + width, abs(difference + shape.w)))
    * (1.0 - clamp(width / shape.y * 0.01, 0.0, 1.0));
  vec2 layerAmount = clamp(borderLayer[layer].xy * mask * 2.0, 0.0, 1.0);
  float amount = band * clamp(transition * mix(4.0, 1.0, clamp(width * 0.5, 0.0, 1.0)), 0.0, 1.0)
    * mix(layerAmount.x, layerAmount.y, weight) * mix(1.0, tint, borderLayer[layer].z);
  return vec2(amount);
}

float mapBorderRoughness(vec3 layerRoughness, vec3 weights) {
  float share2 = weights.z < 1.0 ? weights.y / (1.0 - weights.z) : 0.0;
  vec2 first = mix(layerRoughness.xy, vec2(borderShape[0].x), borderAmount2);
  vec2 second = mix(vec2(mix(first.x, first.y, share2), layerRoughness.z), vec2(borderShape[1].x), borderAmount3);
  return mix(second.x, second.y, weights.z);
}
#endif
`;
