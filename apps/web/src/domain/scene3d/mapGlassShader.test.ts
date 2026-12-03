import { describe, expect, it } from 'vitest';

import { MAP_GLASS_GLSL } from './mapGlassShader';

describe('csgo_glass 0-4', () => {
  it('uses the shading normal for Fresnel and the geometric normal for the transmission path', () => {
    expect(MAP_GLASS_GLSL).toContain('mix(0.04, 1.0, pow(1.0 - max(noV, 0.0), 5.0))');
    expect(MAP_GLASS_GLSL).toContain('(4.0 / 9.0) * (1.0 - geometricNoV * geometricNoV)');
    expect(MAP_GLASS_GLSL).toContain('1.0 / max(0.01, transmittedCosine)');
  });

  it('exports transmitted luma and uses the separate additive tint power', () => {
    expect(MAP_GLASS_GLSL).toContain('dot(vec3(0.2125, 0.7154, 0.0721), transmitted)');
    expect(MAP_GLASS_GLSL).toContain('(transmitted * opacity) * litSurface * pow(tint, vec3(1.6))');
  });
});
