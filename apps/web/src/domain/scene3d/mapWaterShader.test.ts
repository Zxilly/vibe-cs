import { describe, expect, it } from 'vitest';

import { MAP_WATER_GLSL } from './mapWaterShader';

describe('csgo_water_fancy 5c-2', () => {
  it('feeds sampled height and phase back into separate UV accumulators', () => {
    expect(MAP_WATER_GLSL).toContain('base + 3.0 * heightOffset + phase');
    expect(MAP_WATER_GLSL).toContain('-clamp(distanceFactor, 0.0, 0.5)).xyz - 0.5');
    expect(MAP_WATER_GLSL).toContain('heightOffset += normalXY * octaveHeight * waterWaveOptics.x * roughness');
    expect(MAP_WATER_GLSL).toContain('phase += octaveSlope');
  });

  it('shortens the refracted ray using the displaced depth before sampling scene colour', () => {
    const offset = MAP_WATER_GLSL.indexOf('float displaced = waterDepthAt(screenUv + offset)');
    const coverage = MAP_WATER_GLSL.indexOf('offset *= waterSat(10.0', offset);
    const sample = MAP_WATER_GLSL.indexOf('texture(tOpaqueColor, clamp(refractionUv', coverage);
    expect(offset).toBeGreaterThan(-1);
    expect(coverage).toBeGreaterThan(offset);
    expect(sample).toBeGreaterThan(coverage);
  });

  it('filters SSR hits and falls back to the distance-roughened cube on misses', () => {
    expect(MAP_WATER_GLSL).toContain('stepSize *= 1.15');
    expect(MAP_WATER_GLSL).toContain('gap >= 0.0 && gap < thickness * stepSize');
    expect(MAP_WATER_GLSL).toContain('vec3 hit = taps / 9.0');
    expect(MAP_WATER_GLSL).toContain('return mix(fallback, hit * waterSSRTrace.w, confidence)');
    expect(MAP_WATER_GLSL).toContain('clamp(distanceFactor, 0.0, 0.35)), vec2(0.5))) * 6.0');
  });

  it('stretches the wave normal for SSR only and keeps cube/sky reflections on the unstretched normal', () => {
    expect(MAP_WATER_GLSL).toContain('vec3 normal = mat3(viewMatrix) * normalize(vec3(n.x * 6.0, n.y, n.z * 6.0));');
    expect(MAP_WATER_GLSL).toContain('reflect(normalize(position), normalize(normal * vec3(1.0, 2.0, 2.0)))');
    expect(MAP_WATER_GLSL).toContain('vec3 direction = reflect(-view, n);');
  });

  it('weights sun specular by direct light (N·L and local lights) and sunColor as in 5c-2', () => {
    expect(MAP_WATER_GLSL).toContain('vec3 direct = sunColor * (sunVisible * noL);');
    expect(MAP_WATER_GLSL).toContain('colour += direct * sunColor * glint * mix(1.0, waterGlint.w * 0.05, debrisCover) * mirror;');
  });

  it('draws 3D-skybox water opaque over a fixed column', () => {
    const column = MAP_WATER_GLSL.indexOf('float column = 1.0;');
    const opened = MAP_WATER_GLSL.lastIndexOf('#ifdef MAP_WATER_SKY_COPY', column);
    expect(opened).toBeGreaterThan(-1);
    expect(MAP_WATER_GLSL.slice(opened, column)).not.toMatch(/#(?:else|endif)/u);
    const tail = MAP_WATER_GLSL.lastIndexOf('#ifdef MAP_WATER_SKY_COPY');
    expect(MAP_WATER_GLSL.indexOf('return vec4(mapTonemap(colour), 1.0);', tail)).toBeGreaterThan(tail);
  });
});

describe('csgo_water flow normals 19-4', () => {
  it('scrolls two WY taps half a phase apart, including the cycle-dependent offset', () => {
    expect(MAP_WATER_GLSL).toContain('float second = clock + 0.5');
    expect(MAP_WATER_GLSL).toContain('floor(clock) * 0.311 + travel * phase).wy');
    expect(MAP_WATER_GLSL).toContain('floor(second) * 0.311 + 0.5 + travel * fract(second)).wy');
    expect(MAP_WATER_GLSL).toContain('pow(abs(2.0 * phase - 1.0), waterFlowTiming.w)');
  });
});
