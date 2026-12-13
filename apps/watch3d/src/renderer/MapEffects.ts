import { DataTexture, FloatType, RGBAFormat, Vector3, Vector4, type Texture } from 'three';
import type { MapLighting, SandboxFrame, Vec3Tuple } from '../types/sandbox';

export interface Water {
  waveScale: [number, number]; direction: number; speed: number;
  phaseOffset: number; normalStrength: number; sharpness: number; iterations: number;
  frequencyWeights: Vec3Tuple; reflectance: number; fresnelExponent: number;
  maxDepth: number; fogColor: Vec3Tuple; fogStrength: number;
  decayColor: Vec3Tuple; decayStrength: number; specularPower: number; roughness: [number, number];
}

export function waterUniforms(w: Water) {
  return {
    uWaves: { value: [...w.waveScale, w.direction, w.speed] },
    uSlope: { value: [w.phaseOffset, w.normalStrength, w.sharpness, w.iterations] },
    uFrequencies: { value: w.frequencyWeights },
    uGlint: { value: [w.reflectance, w.fresnelExponent, w.specularPower, w.maxDepth] },
    uWaterFog: { value: [...w.fogColor, w.fogStrength] },
    uDecay: { value: [...w.decayColor, w.decayStrength] },
    uWaterRoughness: { value: w.roughness },
  };
}

// map_full.wgsl: advance each octave in Source XY. The web export has no
// height atlas, so use a periodic cross-wave slope in place of its RG sample.
export const waterShader = `
  vec2 slope = vec2(0.), phase = vec2(0.);
  float angle = uWaves.z, shrink = max(uSlope.x, .05);
  float travel = uWaterView.x * uWaves.w * .5;
  for (int i = 0; i < 4; i++) {
    if (float(i) >= uSlope.w) break;
    vec2 waveScale = max(vec2(.05), uWaves.xy * pow(shrink, float(i)));
    float f = 2. * float(i) / max(1., uSlope.w - 1.);
    float weight = mix(mix(uFrequencies.x, uFrequencies.y, saturate(f)),
      uFrequencies.z * uWaterRoughness.x, saturate(f - 1.));
    vec2 scroll = vec2(sin(angle), cos(angle)) * travel / sqrt(waveScale);
    vec2 p = 6.2831853 * ((vSourcePos.xy / 30. + phase) / waveScale + scroll);
    vec2 wave = sin(p + cos(p.yx)) * min(vec2(1.), waveScale.yx / waveScale);
    vec2 delta = wave * (weight * .1 * uSlope.y);
    phase += delta * uSlope.z * waveScale * shrink;
    slope += delta;
    angle += 3.5 / float(i + 1);
  }
  vec3 n = normalize(vec3(slope.x, 1., -slope.y));
  vec3 eye = normalize(transpose(mat3(viewMatrix)) * geometryViewDir);
  float fresnel = clamp(uGlint.x + (1. - uGlint.x) * pow(1. - saturate(dot(n, eye)), max(1., uGlint.y)), .02, .98);
  vec3 reflected = uSkyColor;
  #ifdef USE_ENVMAP
    reflected = getIBLRadiance(geometryViewDir, mat3(viewMatrix) * n, uWaterRoughness.x);
  #endif
  vec3 transmitted = uWaterFog.rgb * baked.rgb;
  if (uWaterView.y > 0.) {
    vec2 uv = gl_FragCoord.xy / vec2(textureSize(uBed, 0));
    float surfaceZ = vViewPosition.z / uWaterView.y;
    vec2 refracted = clamp(uv + n.xz * min(.04, .035 / max(.25, surfaceZ * .01)), .001, .999);
    if (texture2D(uDepth, refracted).r < gl_FragCoord.z) refracted = uv;
    float bed = texture2D(uDepth, refracted).r;
    float bedZ = uWaterView.z * uWaterView.w / mix(uWaterView.w, uWaterView.z, bed) / uWaterView.y;
    float meters = clamp((bedZ - surfaceZ) * .01, 0., uGlint.w);
    vec3 decay = exp(-meters * uDecay.w * (1. - uDecay.rgb));
    transmitted = mix(texture2D(uBed, refracted).rgb * decay, transmitted, 1. - exp(-meters * uWaterFog.w));
    diffuseColor.a = 1.;
  }
  float alignSun = saturate(dot(reflect(-eye, n), uSun.xzy * vec3(1., 1., -1.)));
  float specPower = max(uGlint.z, 16.);
  float glint = pow(alignSun, specPower) * .1 + pow(alignSun, specPower * 10.);
  outgoingLight = mix(transmitted, reflected, fresnel) + uSunColor * glint * baked.a * fresnel * smokeVisibility(vSourcePos);
`;

function smokeBuffer(count: number) {
  return new DataTexture(new Float32Array(count * 8), 2, count, RGBAFormat, FloatType);
}

export class MapEffects {
  sky: DataTexture | null = null;
  hasWater = false;
  readonly uniforms = {
    uDirection: { value: null as Texture | null },
    uDepth: { value: null as Texture | null }, uBed: { value: null as Texture | null },
    uWaterView: { value: new Vector4() }, uSkyColor: { value: new Vector3() },
    uSun: { value: new Vector3() }, uSunColor: { value: new Vector3() },
    uSmokeCount: { value: 0 }, uSmoke: { value: smokeBuffer(1) },
  };

  // ParticleShadowSystem consumes sun visibility before lighting. Replay
  // clouds expose a radius and opacity instead of the native caster atlas.
  readonly declarations = `
    uniform vec3 uSun;
    uniform int uSmokeCount;
    uniform highp sampler2D uSmoke;
    float smokeVisibility(vec3 receiver) {
      float visibility = 1.;
      for (int i = 0; i < uSmokeCount; i++) {
        vec4 cloud = texelFetch(uSmoke, ivec2(0, i), 0);
        vec3 ray = (cloud.xyz - receiver) / cloud.w;
        float along = dot(ray, uSun);
        if (along <= 0. || ray.z < 0.) continue;
        vec3 offset = ray - along * uSun;
        float shadow = 1. - smoothstep(.54, .98, length(offset * vec3(1., 1., 1.2)));
        visibility *= 1. - shadow * texelFetch(uSmoke, ivec2(1, i), 0).r;
      }
      return visibility;
    }
    #ifdef S2_WATER
      uniform highp sampler2D uDepth, uBed;
      uniform vec4 uWaterView, uWaves, uSlope, uGlint, uWaterFog, uDecay;
      uniform vec3 uFrequencies, uSunColor, uSkyColor;
      uniform vec2 uWaterRoughness;
    #endif
  `;

  setLighting(light: MapLighting) {
    const u = this.uniforms;
    u.uSun.value.fromArray(light.sunDirection).normalize();
    u.uSkyColor.value.fromArray(light.skyColor);
    u.uSunColor.value.fromArray(light.sunColor).multiplyScalar(light.sunIntensity);
  }

  pushFrame(frame: SandboxFrame | null) {
    const { uSmoke, uSmokeCount } = this.uniforms;
    uSmokeCount.value = 0;
    if (!frame?.smokes.length) return;
    if (uSmoke.value.image.height < frame.smokes.length) {
      uSmoke.value.dispose();
      uSmoke.value = smokeBuffer(frame.smokes.length);
    }
    for (const { position: p, radius, opacity, startTick, endTick } of frame.smokes) {
      if (radius <= 0 || opacity <= 0 || frame.tick < startTick || frame.tick >= endTick) continue;
      uSmoke.value.image.data!.set([p.x, p.y, p.z + .36 * radius, radius, Math.min(1, opacity)], uSmokeCount.value++ * 8);
    }
    uSmoke.value.needsUpdate = true;
  }

  dispose() { this.uniforms.uSmoke.value.dispose(); }
}
