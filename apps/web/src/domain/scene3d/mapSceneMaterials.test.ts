import { DataTexture, ShaderLib, Texture, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';
import { describe, expect, it } from 'vitest';

import type { MapBatch, MapMaterial } from '../../data/mapSceneBinary';
import { createSurfaceMaterial, type SurfacePass } from './mapSceneMaterials';

const opaque: MapMaterial = {
  texture: null, tintMask: null, alpha: 'opaque', alphaCutoff: 0, opacity: 1,
  twoSided: false, unlit: false, uvScale: [1, 1], uvOffset: [0, 0], scroll: [0, 0],
  animation: null, blend: null, water: null, surfaceLayers: [],
};
const water: MapMaterial = {
  ...opaque,
  water: {
    waves: 0, debris: null, depth: 16, planeOffset: 0, glossiness: 0.75, maxDepth: 1, fogStrength: 1, decayStrength: 1,
    fogColor: [0, 0, 0], decayColor: [0, 0, 0], fogShadowStrength: 1, darkening: 1,
    iterations: 1, frequencyWeights: [1, 1, 1], phaseOffset: 0, sharpness: 1, normalStrength: 1,
    roughness: [0, 0], debrisRange: [0, 0], debrisScale: 1, debrisSharpness: 1, debrisReflectance: 0,
    debrisTint: [0, 0, 0], reflectance: 0, fresnelExponent: 1, specularPower: 1,
    waveScale: [1, 1], direction: 0, speed: 0,
  },
};

const emptyBatch: MapBatch = {
  material: 0, overlay: false, order: 0, uvOrigin: [0, 0], uvStep: [1, 1],
  positions: new Uint16Array(), uvs: new Uint16Array(), uvs2: null, tints: null,
  paint: null, colors: null, indices: new Uint16Array(), sections: [],
  light: null, lightmapUvs: null,
};

function surfacePass(material: MapMaterial, white: Texture): SurfacePass {
  return {
    textures: [], materials: [material], texture: () => white, white, fullMask: white,
    whiteOcclusion: new Set(), uniforms: { mapLocalLightData: { value: white } }, reflective: false,
    clipping: null, grid: { origin: [0, 0, 0], step: [1, 1, 1] }, worldScale: 1, sky: false,
  };
}

describe('baked local light receivers', () => {
  it.each<{ light: 'lightmap' | 'vertex' | 'none'; material: MapMaterial; sky: boolean; receives: boolean }>([
    { light: 'lightmap', material: opaque, sky: false, receives: true },
    { light: 'vertex', material: opaque, sky: false, receives: true },
    { light: 'none', material: opaque, sky: false, receives: true },
    { light: 'none', material: { ...opaque, unlit: true }, sky: false, receives: false },
    { light: 'none', material: { ...opaque, alpha: 'additive' }, sky: false, receives: false },
    { light: 'lightmap', material: opaque, sky: true, receives: false },
    { light: 'lightmap', material: water, sky: false, receives: false },
  ])('binds the receiver for a $light surface with sky=$sky, receives=$receives', ({ light, material, sky, receives }) => {
    const white = new Texture();
    const batch: MapBatch = {
      ...emptyBatch,
      light: light === 'none' ? null : new Uint8Array(4),
      lightmapUvs: light === 'lightmap' ? new Uint16Array(2) : null,
    };
    const surface = createSurfaceMaterial(batch, { ...surfacePass(material, white), sky }, 0);
    expect('MAP_BAKED_LOCAL_LIGHTS' in surface.material.defines!).toBe(receives);
    surface.material.dispose();
    white.dispose();
  });

  it('omits the baked light program for a lightmapped batch without a map light binding', () => {
    const white = new Texture();
    const batch = { ...emptyBatch, lightmapUvs: new Uint16Array(2), light: new Uint8Array(4) };
    const { material } = createSurfaceMaterial(batch, { ...surfacePass(opaque, white), uniforms: {} }, 0);
    const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
    material.onBeforeCompile(shader, null as unknown as WebGLRenderer);
    expect(material.defines).not.toHaveProperty('MAP_BAKED_LOCAL_LIGHTS');
    expect(shader.fragmentShader).not.toContain('uniform int mapLocalLightCount');
    material.dispose();
    white.dispose();
  });
});

it('binds a tint sampler only when the material authors a mask', () => {
  const white = new Texture();
  for (const tintMask of [null, 0]) {
    const { material } = createSurfaceMaterial(emptyBatch, surfacePass({ ...opaque, tintMask }, white), 0);
    const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
    material.onBeforeCompile(shader, null as unknown as WebGLRenderer);
    expect('tintMask' in shader.uniforms).toBe(tintMask !== null);
    material.dispose();
  }
  white.dispose();
});

it('feathers the water perimeter without treating the UV-split interior diagonal as an edge', () => {
  const white = new Texture();
  const batch = {
    ...emptyBatch,
    positions: Uint16Array.of(0, 0, 3, 10, 0, 3, 10, 10, 3, 0, 0, 3, 10, 10, 3, 0, 10, 3),
    indices: Uint16Array.of(0, 1, 2, 3, 4, 5),
  };
  const { material } = createSurfaceMaterial(batch, surfacePass(water, white), 0);
  const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
  material.onBeforeCompile(shader, null as unknown as WebGLRenderer);
  expect(material.defines).toHaveProperty('MAP_WATER_PERIMETER');
  const table = shader.uniforms['mapWaterEdgeLookup']!.value as DataTexture;
  expect([...table.image.data!.slice(0, 2)]).toEqual([1, 4]);
  let disposed = false;
  table.addEventListener('dispose', () => { disposed = true; });
  material.dispose();
  expect(disposed).toBe(true);
  white.dispose();
});
