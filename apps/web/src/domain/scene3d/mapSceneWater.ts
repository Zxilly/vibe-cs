/**
 * Water: waves from a scrolling normal texture, a fogged and decaying body, an
 * optional floating debris layer, the glint of the sun and the lights, and a reflection. As
 * F_REFLECTION_TYPE asks, it reflects a flat colour, or the environment map
 * picked for it, corrected against its box (VRF envmap.slang). Type 2 adds screen
 * space reflections in the game, which are not drawn. Water no environment map
 * covers reflects nothing, as at lightmap version 8.2; in the 3D skybox, which
 * ships none, it reflects the sky cube, and nothing shows through it.
 * GLSL pieces for the hooks of mapSceneShaders, and their defines and uniforms.
 */
import { Matrix3, Vector4, type Texture } from 'three';

import type { MapCube } from '../../data/vmsc/sky';
import type { MapWater } from '../../data/vmsc/water';
import { waveOctaves, waveOffsets } from './mapSceneMath';
import type { Defines, SurfacePass, Uniforms } from './mapSceneMaterials';
import { cubeLevels } from './mapSceneSky';

export const WATER_VARYINGS = `#ifdef MAP_WATER
  varying vec3 vWorld;
#endif`;

export const WATER_PROJECT = `#ifdef MAP_WATER
  vWorld = (modelMatrix * vec4(transformed, 1.0)).xyz;
#endif`;

export const WATER = `
uniform sampler2D wavesMap;
uniform vec4 waveOctave[4];   // scale, low to medium weight, share of the high weight
uniform vec2 waveOffset[4];
uniform int waveIterations;
uniform vec4 waveShape;       // high weight, sharpness, phase offset, normal strength
uniform vec4 waterColumn;     // depth, maximum depth, fog strength, decay strength
uniform vec4 waterBody;       // fog shadow strength, darkening, world units per Source unit, 1 in the 3D skybox
uniform vec2 waterRoughness;
uniform vec3 waterFogColor;
uniform vec3 decayColor;
uniform vec4 waterGlint;      // reflectance, fresnel exponent, specular power, debris reflectance
uniform vec3 waterSpecular;   // specular normal multiple, bloom boost strength, bloom boost threshold
uniform vec4 waterReflection; // flat reflection colour, environment map brightness
#ifdef MAP_WATER_CAPTURE
  uniform samplerCube captureCube;
  uniform vec3 captureOrigin;     // Source units
  uniform mat3 captureRotation;   // Source world to box
  uniform vec3 captureMins;
  uniform vec3 captureMaxs;
  uniform vec4 captureNormalization;
  uniform vec4 captureLevels;     // roughness, distance blur, blurriest level, levels not shipped

  /* The environment map along the reflection of view about normal (VRF GetEnvironmentNoBRDF). */
  vec3 captureReflection(vec3 view, vec3 normal, vec2 waveUv) {
    vec2 dx = dFdx(waveUv);
    vec2 dy = dFdy(waveUv);
    float distant = 0.5 * pow(max(dot(dx, dx), dot(dy, dy)), 0.1) * captureLevels.y;
    float rough = mix(captureLevels.x, 1.0, clamp(distant, 0.0, 0.35));
    // Rougher reflections bend towards the normal.
    float squared = rough * rough;
    float smoothness = clamp(1.0 - squared, 0.0, 1.0);
    vec3 r = normalize(mix(normal, reflect(-view, normal), smoothness * (sqrt(smoothness) + squared)));
    vec3 local = captureRotation * (sourceVector(vWorld) - captureOrigin);
    vec3 direction = captureRotation * sourceVector(r);
    // Where the reflection leaves the box, giving way to the plain direction as the surface gets rougher. One
    // environment map serves the whole surface: past the box, the reflection starts where the pixel is.
    vec3 exits = max((captureMaxs - local) / direction, (captureMins - local) / direction);
    vec3 hit = local + direction * max(min(min(exits.x, exits.y), exits.z), 0.0);
    float lod = max(sqrt(rough) * captureLevels.z - captureLevels.w, 0.0);
    vec3 environment = textureLod(captureCube, mix(hit, direction, rough), lod).rgb * waterReflection.w;
    // Scaled down by the capture's own brightness along the normal.
    float luma = dot(vec4(sourceVector(normal), 1.0), captureNormalization);
    return environment * (luma <= 0.0 ? 1.0 : min(1.0 / luma, 1.0));
  }
#endif
#ifdef MAP_WATER_DEBRIS
  uniform sampler2D debrisMap;
  uniform vec4 debrisShape;   // amount range, scale, edge sharpness
  uniform vec3 debrisTint;
#endif

vec4 shadeWater() {
  // The Source horizontal plane in Source units. The waves read it at a thirtieth,
  // which VRF's csgo_water_fancy calls "another arbitrary scale".
  vec2 plane = vec2(vWorld.x, -vWorld.z) * waterBody.z;
  vec2 base = plane / 30.0;
  float rough = max(0.0, mix(waterRoughness.x, waterRoughness.y, vPaint.r));
  vec2 slope = vec2(0.0);
  vec2 phase = vec2(0.0);
  vec2 footprint = fwidth(base);
  for (int i = 0; i < 4; i++) {
    if (i >= waveIterations) break;
    vec2 scale = waveOctave[i].xy;
    float weight = mix(waveOctave[i].z, waveShape.x * rough, waveOctave[i].w);
    // Repeats under one pixel. The mip chain stops before the waves average
    // out, and a far sea would sparkle like static, so they are faded instead.
    vec2 repeats = footprint / scale;
    weight *= 1.0 - smoothstep(0.06, 0.4, max(repeats.x, repeats.y));
    vec2 wave = texture2D(wavesMap, waveOffset[i] + (base + phase) / scale).xy - 0.5;
    vec2 octave = wave * 2.0 * min(vec2(1.0), scale.yx / scale.xy) * (weight * 0.1);
    slope += octave;
    phase += octave * waveShape.y * scale * waveShape.z;
  }

  vec3 toCamera = cameraPosition - vWorld;
  vec3 view = normalize(toCamera);
  // A measured depth seen along the view ray stands in for the depth behind the pixel. The 3D skybox reads no depth:
  // its column is a hundred units (VRF csgo_water_fancy SampleSceneBehind).
  float column = waterBody.w > 0.0 ? min(waterColumn.y, 1.0) : min(waterColumn.y, waterColumn.x / max(abs(view.y), 0.15) * 0.01);
  slope *= rough * 2.0 * waveShape.w * (1.0 + 8.0 * clamp(0.2 - column, 0.0, 1.0));

  vec3 flatNormal = mapNormal();
  vec4 light = mapLighting();
  // Source x, y to world x, -z.
  vec3 tilt = vec3(slope.x, 0.0, -slope.y);
  vec3 rippled = normalize(flatNormal + tilt * 3.0);
  // The sun and the run-time lights on the waves, which both light the body and glint. They take the wave normal as
  // it is (VRF csgo_water_fancy: DiffuseDirect and CalculateBarnLighting read mat.NormalMap); the thrice steeper one
  // serves the fresnel, and pushed further, the glint's alignment.
  vec3 unused;
  vec3 direct = mapDirect(normalize(flatNormal + tilt), light.a, unused);
  vec3 total = light.rgb + direct;

  vec3 decay = exp((decayColor - 1.0) * waterColumn.w * column);
  float fog = 1.0 - exp(-column * waterColumn.z);
  vec3 body = waterFogColor * mix(decay, vec3(1.0), clamp(waterColumn.z * 0.04, 0.0, 1.0));

  float edge = 0.0;
  float suppression = 0.0;
  float cover = 0.0;
  vec3 albedo = body * fog * waterBody.x;
  #ifdef MAP_WATER_DEBRIS
    float amount = clamp(mix(debrisShape.x, debrisShape.y, vPaint.b), 0.0, 1.0);
    vec4 debris = texture2D(debrisMap, plane / debrisShape.z + phase * 0.01);
    edge = clamp((debris.a - (1.0 - amount)) * debrisShape.w, 0.0, 1.0);
    suppression = max(0.0, 1.0 - 2.0 * debris.a);
    cover = clamp(1.0 - suppression * 10.0, 0.0, 1.0) * edge;
    albedo = mix(albedo, debris.rgb * (cover * 0.5 + 0.5) * debrisTint, clamp(edge - suppression, 0.0, 1.0));
  #endif

  float open = clamp(1.0 - edge + suppression, 0.0, 1.0);
  float through = open * (1.0 - fog);
  float scatter = clamp(fog * open * (1.0 - waterBody.x), 0.0, 1.0);
  vec3 colour = mix(total * albedo * (1.0 - through), body * 4.0 * light.rgb, scatter);
  float behind = through * waterBody.y * dot(decay, LUMA) * (1.0 - scatter);

  float reflectance = mix(waterGlint.x, waterGlint.w, cover);
  float fresnel = pow(max(1.0 - clamp(dot(view, rippled), 0.0, 1.0), 1e-9), waterGlint.y);
  float modulation = (fresnel * (1.0 - reflectance) + reflectance) * (1.0 - edge * 0.75) * 1.5;
  float mirror = clamp(modulation, 0.0, 1.0);

  // The glint's normal is pushed past the wave normal, the further the more, in Source units.
  float range = length(toCamera) * waterBody.z;
  vec3 glintNormal = normalize(mix(flatNormal, rippled, waterSpecular.x * (1.0 + range * 0.0005)));
  float aligned = clamp(dot(sunDirection, reflect(-view, glintNormal)), 1e-4, 1.0);
  float exponent = mix(waterGlint.z, waterGlint.w * 8.0, edge) * mix(2.0, 0.2, clamp(rough, 0.0, 1.0));
  float glint = pow(aligned, exponent) * 0.1 + pow(aligned, exponent * 10.0);
  // Its core is boosted far past the light, to bloom.
  glint += max(glint - (1.0 - waterSpecular.z), 0.0) * waterSpecular.y;
  // The glint is the direct light, the lights' as well as the sun's, times the sun's specular factor and colour,
  // and the reflection's share unclamped (VRF csgo_water_fancy SpecularDirect).
  colour += direct * sunColor * glint * mix(1.0, waterGlint.w * 0.05, edge) * modulation;

  // Stretched up and down the screen, so that the reflection streaks vertically.
  vec3 reflectionNormal = mat3(viewMatrix) * normalize(flatNormal + tilt * 6.0);
  reflectionNormal.yz *= 2.0;
  reflectionNormal = normalize(reflectionNormal) * mat3(viewMatrix);
  #if defined(MAP_WATER_CAPTURE)
    vec3 reflected = captureReflection(view, reflectionNormal, base);
  #elif defined(MAP_WATER_REFLECTION)
    vec3 reflected = sampleSky(reflect(-view, reflectionNormal)) * waterReflection.w;
  #else
    vec3 reflected = waterReflection.rgb;
  #endif
  colour = mix(colour, reflected, mirror);

  // Premultiplied: what lies behind keeps this share of its light, and is fogged where it lies. Nothing shows through
  // the 3D skybox's water.
  float keep = behind * (1.0 - mirror) * (1.0 - waterBody.w);
  return vec4(mapFog(colour, 1.0 - keep), 1.0 - keep);
}
`;

/** What a water surface reflects. */
export type WaterReflection = 'flat' | 'capture' | 'sky';

/** The 3D skybox has no environment maps: its water reflects the sky cube, where there is one. */
export function waterReflection(water: MapWater, pass: SurfacePass): WaterReflection {
  if (water.reflectionType === 0) return 'flat';
  if (water.capture !== null && !pass.sky) return 'capture';
  return pass.sky && pass.reflective ? 'sky' : 'flat';
}

/** `debris`: the debris layer is drawn. */
export function waterDefines(debris: boolean, reflection: WaterReflection): Defines {
  const defines: Defines = { MAP_WATER: '' };
  if (debris) defines['MAP_WATER_DEBRIS'] = '';
  if (reflection === 'capture') defines['MAP_WATER_CAPTURE'] = '';
  if (reflection === 'sky') defines['MAP_WATER_REFLECTION'] = '';
  return defines;
}

/** The environment map of a water surface's capture, and its upload. */
function captureUniforms(water: MapWater, cube: MapCube, texture: Texture): Uniforms {
  const capture = water.capture!;
  const [x, y, z] = capture.rotation;
  return {
    captureCube: { value: texture },
    captureOrigin: { value: capture.origin },
    captureRotation: { value: new Matrix3().set(...x, ...y, ...z) },
    captureMins: { value: capture.mins },
    captureMaxs: { value: capture.maxs },
    captureNormalization: { value: new Vector4(...capture.normalization) },
    captureLevels: {
      // VRF's level count less two (envmap.slang GetEnvMapLOD): CS2's environment map arrays stop at 4 texels a face.
      value: new Vector4(Math.max(0.01, 1 - water.glossiness), water.reflectionDistance, ...cubeLevels(cube)),
    },
  };
}

/** The waves move with time; the rest is still. */
export function waterUniforms(
  water: MapWater, debris: boolean, reflection: WaterReflection, pass: SurfacePass,
): { uniforms: Uniforms; setTime: (seconds: number) => void } {
  const [, , high] = water.frequencyWeights;
  const [rough, roughest] = water.roughness;
  const waveOffset = new Float32Array(8);
  const uniforms: Uniforms = {
    wavesMap: { value: pass.texture(water.waves, false) },
    waveOctave: { value: new Float32Array(waveOctaves(water).flat()) },
    waveOffset: { value: waveOffset },
    waveIterations: { value: water.iterations },
    waveShape: { value: new Vector4(high, water.sharpness, water.phaseOffset, water.normalStrength) },
    waterColumn: { value: new Vector4(water.depth, water.maxDepth, water.fogStrength, water.decayStrength) },
    waterBody: { value: [water.fogShadowStrength, water.darkening, pass.worldScale, pass.sky ? 1 : 0] },
    // From far away, in the sky, water is at its roughest.
    waterRoughness: { value: [pass.sky ? roughest : rough, roughest] },
    waterFogColor: { value: water.fogColor },
    decayColor: { value: water.decayColor },
    waterGlint: { value: new Vector4(water.reflectance, water.fresnelExponent, water.specularPower, water.debrisReflectance) },
    waterSpecular: { value: [water.specularNormalMultiple, water.bloomBoostStrength, water.bloomBoostThreshold] },
    // Water that would reflect an environment map but has none reflects nothing.
    waterReflection: {
      value: new Vector4(...(water.reflectionType === 0 ? water.simpleSkyReflection : [0, 0, 0]), water.environmentBrightness),
    },
    ...(reflection !== 'capture' ? {} : captureUniforms(water, pass.cubes[water.capture!.cube]!, pass.cube(water.capture!.cube))),
    ...(!debris ? {} : {
      debrisMap: { value: pass.texture(water.debris!, true) },
      debrisShape: { value: new Vector4(water.debrisRange[0], water.debrisRange[1], water.debrisScale, water.debrisSharpness) },
      debrisTint: { value: water.debrisTint },
    }),
  };
  return { uniforms, setTime: (seconds) => waveOffset.set(waveOffsets(water, seconds).flat()) };
}
