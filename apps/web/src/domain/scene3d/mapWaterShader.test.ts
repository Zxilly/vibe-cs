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
});

describe('csgo_water flow normals 19-4', () => {
  it('scrolls two WY taps half a phase apart, including the cycle-dependent offset', () => {
    expect(MAP_WATER_GLSL).toContain('float second = clock + 0.5');
    expect(MAP_WATER_GLSL).toContain('floor(clock) * 0.311 + travel * phase).wy');
    expect(MAP_WATER_GLSL).toContain('floor(second) * 0.311 + 0.5 + travel * fract(second)).wy');
    expect(MAP_WATER_GLSL).toContain('pow(abs(2.0 * phase - 1.0), waterFlowTiming.w)');
  });
});
