import { BoxGeometry, DataTexture, Mesh, PerspectiveCamera, Vector2, Vector3, Vector4, type Texture } from 'three';
import { float, texture, uniform, vec3 } from 'three/tsl';
import { WGSLNodeBuilder, WebGPURenderer, type MeshBasicNodeMaterial } from 'three/webgpu';
import { describe, expect, it } from 'vitest';

import type { MapBatch, MapMaterial } from '../../data/mapSceneBinary';
import { createNeutralMapFogUniforms } from './mapAtmosphereShader';
import { createBakedLocalLightUniforms } from './mapLocalLights';
import {
  createSurfaceMaterial, type SurfaceMaterialMeta, type SurfacePass,
} from './mapSceneMaterials';
import { createNeutralLocalIblUniforms, type MapSharedPassUniforms } from './mapSceneShaders';

const opaque: MapMaterial = {
  texture: null, tintMask: null, alpha: 'opaque', alphaCutoff: 0, opacity: 1,
  twoSided: false, unlit: false, uvScale: [1, 1], uvOffset: [0, 0], scroll: [0, 0],
  animation: null, blend: null, water: null, surfaceLayers: [],
};
const water: MapMaterial = {
  ...opaque,
  alpha: 'blend',
  water: {
    shader: {
      kind: 'fancy', wavesHeightOffset: 1.5, wavesNormalJitter: 0.1, reflectionDistanceEffect: 0.25,
      edgeShapeEffect: 1, edgeHardness: 10, debrisWobble: 1, debrisOilyness: 0.1, cubeIntensity: 1, environmentBrightness: 1,
      cubeRoughness: [0.25, 0.25], triplanarCaustics: false, specularNormalMultiple: 2, specularBloomThreshold: 0.7, specularBloomStrength: 100,
      ssr: { steps: 35, stepSize: 0.1, jitter: 0.005, thickness: 2.5, brightness: 1, boost: 0, boostThreshold: 1 },
    },
    waves: 0, debris: null, depth: 16, planeOffset: 0, glossiness: 0.75, maxDepth: 1, fogStrength: 1, decayStrength: 1,
    fogColor: [0, 0, 0], decayColor: [0, 0, 0], fogShadowStrength: 1, darkening: 1,
    iterations: 1, frequencyWeights: [1, 1, 1], phaseOffset: 0, sharpness: 1, normalStrength: 1,
    roughness: [0, 0], debrisRange: [0, 0], debrisScale: 1, debrisSharpness: 1, debrisReflectance: 0,
    debrisTint: [0, 0, 0], reflectance: 0, fresnelExponent: 1, specularPower: 1,
    waveScale: [1, 1], direction: 0, speed: 0,
  },
};
const flowWater: MapMaterial = {
  ...water,
  water: {
    ...water.water!,
    shader: {
      kind: 'flow', worldPositionScale: 1, worldUvScale: 1, normalUvScale: 1, noiseUvScale: 1, timeScale: 1,
      phaseInterval: 1, scrollDistance: 1, lerpExponent: 1, noiseStrength: 1, bumpStrength: 1, refractionAmount: 1,
      clipAdjustment: 0, depthStart: 0, depthEnd: 1, reflectionPower: 1, flowMap: 0, noiseMap: 0,
      refractionTint: [1, 1, 1], reflectionDirection: [0, 0, 1], reflectionColor: [1, 1, 1],
    },
  },
};

const emptyBatch: MapBatch = {
  material: 0, overlay: false, order: 0, uvOrigin: [0, 0], uvStep: [1, 1],
  positions: new Uint16Array(), uvs: new Uint16Array(), uvs2: null, tints: null,
  paint: null, colors: null, indices: new Uint16Array(), sections: [],
  light: null, lightmapUvs: null,
};

function compileWgsl(material: MeshBasicNodeMaterial): { vertexShader: string; fragmentShader: string } {
  const geo = new BoxGeometry(1, 1, 1);
  const mesh = new Mesh(geo, material);
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  (renderer as unknown as { hasFeature: () => boolean; backend: { renderer: unknown } }).hasFeature = () => true;
  (renderer as unknown as { backend: { renderer: unknown } }).backend.renderer = renderer;
  const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    vertexShader: string;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  geo.dispose();
  return { vertexShader: builder.vertexShader, fragmentShader: builder.fragmentShader };
}

function makeShared(white: Texture, withLocalLights: boolean): { shared: MapSharedPassUniforms; dispose(): void } {
  const whiteNode = texture(white);
  const localLights = withLocalLights ? createBakedLocalLightUniforms([]) : null;
  const shared: MapSharedPassUniforms = {
    mapDepthOnly: uniform(false),
    mapMaterialTime: uniform(0),
    mapPomStrength: uniform(1),
    mapClipPlane: uniform(new Vector4(0, 0, 0, 1)),
    tonemap: {
      mapOutputLinear: uniform(false),
      toneCurve: uniform(new Vector4(0.1, 0.2, 0.3, 0.4)),
      toneRange: uniform(new Vector4(0.05, 1, 10, 1)),
    },
    localIbl: createNeutralLocalIblUniforms(),
    mapIblBrdfStart: null,
    wetWavesRegion: null,
    mapBrdf: null,
    fog: createNeutralMapFogUniforms(),
    lightmap: {
      irradianceMap: whiteNode,
      shadowMap: whiteNode,
      shadowMask: uniform(new Vector4(1, 0, 0, 0)),
      lightmapScale: uniform(new Vector2(1, 1)),
      directionalMap: null,
    },
    sunDirection: uniform(new Vector3(0, 1, 0)),
    sunColor: uniform(new Vector3(1, 1, 1)),
    receivesSun: true,
    localLights: localLights?.uniforms ?? null,
    foliageWindDirection: uniform(new Vector3(0, -1, 0)),
    foliageWindStrength: uniform(0.5),
    foliageProbes: null,
    shadowHooks: {},
  };
  return { shared, dispose: () => localLights?.dispose() };
}

function surfacePass(material: MapMaterial, white: Texture, shared: MapSharedPassUniforms): SurfacePass {
  return {
    textures: [], materials: [material], texture: () => white, white, fullMask: white,
    whiteOcclusion: new Set(), shared, reflective: false,
    clipping: null, grid: { origin: [0, 0, 0], step: [1, 1, 1] }, worldScale: 1, sky: false,
  };
}

describe('baked local light receivers on NodeMaterial', () => {
  it.each<{ light: 'lightmap' | 'vertex' | 'none'; material: MapMaterial; sky: boolean; receives: boolean }>([
    { light: 'lightmap', material: opaque, sky: false, receives: true },
    { light: 'vertex', material: opaque, sky: false, receives: true },
    { light: 'none', material: opaque, sky: false, receives: true },
    { light: 'none', material: { ...opaque, unlit: true }, sky: false, receives: false },
    { light: 'none', material: { ...opaque, alpha: 'additive' }, sky: false, receives: false },
    { light: 'lightmap', material: opaque, sky: true, receives: false },
    { light: 'lightmap', material: water, sky: false, receives: true },
    { light: 'vertex', material: water, sky: false, receives: false },
    { light: 'lightmap', material: water, sky: true, receives: false },
    { light: 'lightmap', material: flowWater, sky: false, receives: false },
  ])('binds the receiver for a $light surface with sky=$sky, receives=$receives', ({ light, material, sky, receives }) => {
    const white = new DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1);
    const env = makeShared(white, true);
    const batch: MapBatch = {
      ...emptyBatch,
      light: light === 'none' ? null : new Uint8Array(4),
      lightmapUvs: light === 'lightmap' ? new Uint16Array(2) : null,
    };
    const surface = createSurfaceMaterial(batch, { ...surfacePass(material, white, env.shared), sky }, 0);
    expect('MAP_BAKED_LOCAL_LIGHTS' in surface.featureFlags).toBe(receives);
    const wgsl = compileWgsl(surface.material);
    expect(wgsl.fragmentShader.length).toBeGreaterThan(100);
    surface.material.dispose();
    env.dispose();
    white.dispose();
  });

  it('omits the baked light path for a lightmapped batch without a map light binding', () => {
    const white = new DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1);
    const env = makeShared(white, false);
    const batch = { ...emptyBatch, lightmapUvs: new Uint16Array(2), light: new Uint8Array(4) };
    const { material, featureFlags } = createSurfaceMaterial(batch, surfacePass(opaque, white, env.shared), 0);
    expect(featureFlags).not.toHaveProperty('MAP_BAKED_LOCAL_LIGHTS');
    const wgsl = compileWgsl(material);
    expect(wgsl.fragmentShader).not.toContain('for (');
    material.dispose();
    env.dispose();
    white.dispose();
  });
});

it('lights lightmapped fancy water with baked local lights and compiles to WGSL', () => {
  const white = new DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1);
  const env = makeShared(white, true);
  const batch = { ...emptyBatch, lightmapUvs: new Uint16Array(2), light: new Uint8Array(4) };
  const { material, featureFlags } = createSurfaceMaterial(batch, surfacePass(water, white, env.shared), 0);
  expect(featureFlags).toMatchObject({ MAP_WATER: true, MAP_BAKED_LOCAL_LIGHTS: true });
  const wgsl = compileWgsl(material);
  expect(wgsl.fragmentShader).toContain('textureLoad');
  material.dispose();
  env.dispose();
  white.dispose();
});

it('binds a tint sampler only when the material authors a mask', () => {
  const white = new DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1);
  const env = makeShared(white, false);
  for (const tintMask of [null, 0]) {
    const { material } = createSurfaceMaterial(emptyBatch, surfacePass({ ...opaque, tintMask }, white, env.shared), 0);
    const meta = material.userData['surfaceMeta'] as SurfaceMaterialMeta;
    expect(meta.tintMaskTexture !== null).toBe(tintMask !== null);
    compileWgsl(material);
    material.dispose();
  }
  env.dispose();
  white.dispose();
});

it('binds the fancy water SSR combo, updates its clock, and supports Phase 2 shadow hooks cleanly', () => {
  const white = new DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1);
  const env = makeShared(white, true);
  const { material, setTime, featureFlags } = createSurfaceMaterial(emptyBatch, surfacePass(water, white, env.shared), 0);
  const meta = material.userData['surfaceMeta'] as SurfaceMaterialMeta;
  expect(featureFlags).toHaveProperty('MAP_WATER_SSR', true);
  expect(meta.water?.kind).toBe('fancy');
  const fancy = meta.water?.kind === 'fancy' ? meta.water : null;
  expect(fancy?.ssr?.waterSSRSteps.value).toBe(35);
  setTime?.(2.5);
  expect(fancy?.waterTime.value).toBe(2.5);
  compileWgsl(material);
  material.dispose();

  // Verify shadowHooks plug cleanly into opaque surfaces without shader recompilation
  const hooked = createSurfaceMaterial(
    { ...emptyBatch, lightmapUvs: new Uint16Array(2), light: new Uint8Array(4) },
    {
      ...surfacePass(opaque, white, env.shared),
      shadowHooks: {
        sunShadowVisibility: () => float(0.42),
        smokeShadowVisibility: () => float(0.73),
        localShadowVisibility: () => float(0.84),
        dynamicPointLighting: () => vec3(0.2, 0.1, 0.05),
      },
    },
    0,
  );
  const wgsl = compileWgsl(hooked.material);
  expect(wgsl.fragmentShader).toContain('0.42');
  expect(wgsl.fragmentShader).toContain('0.73');
  expect(wgsl.fragmentShader).toContain('0.84');
  hooked.material.dispose();
  env.dispose();
  white.dispose();
});
