import { BoxGeometry, DataTexture, Mesh, PerspectiveCamera, Vector2, Vector3, Vector4 } from 'three';
import { texture, uniform } from 'three/tsl';
import { WGSLNodeBuilder, WebGPURenderer, type MeshBasicNodeMaterial } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import { decodeMapScene, type MapMaterialEffects } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import { createDirectionalActorProbeUniforms } from './mapActorProbes';
import { createNeutralMapFogUniforms } from './mapAtmosphereShader';
import { bindFoliageProbes } from './mapFoliageShading';
import { createBakedLocalLightUniforms } from './mapLocalLights';
import {
  createSurfaceMaterial, type SurfaceMaterialMeta, type SurfacePass,
} from './mapSceneMaterials';
import { createNeutralLocalIblUniforms, type MapSharedPassUniforms } from './mapSceneShaders';

const foliage: NonNullable<MapMaterialEffects['foliage']> = {
  noiseMap: null, wind: null,
  surface: { normalRoughness: [1.2, 1.24, 1.5] },
};

const transmissive: NonNullable<MapMaterialEffects['transmissive']> = {
  texture: 1, useAlbedo: false, disableShadows: true,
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

function compile(
  lighting: 'lightmap' | 'probe',
  effect: NonNullable<MapMaterialEffects['foliage']> | null,
  twoSided = true,
  options: {
    readonly transmissive?: NonNullable<MapMaterialEffects['transmissive']> | null;
    readonly dontFlipBackfaceNormals?: boolean;
  } = {},
) {
  const scene = decodeMapScene(mockMapScene());
  const batch = {
    ...scene.batches[0]!, material: 0, overlay: false,
    light: new Uint8Array(4), lightmapUvs: lighting === 'lightmap' ? new Uint16Array(2) : null,
  };
  const white = new DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1);
  const probes = createDirectionalActorProbeUniforms();
  const localLights = createBakedLocalLightUniforms([]);
  const loadTex = vi.fn(() => white);
  const source = scene.materials[0]!;
  const transmissiveEffect = options.transmissive !== undefined ? options.transmissive : (effect === null ? null : transmissive);
  const dontFlipBackfaceNormals = options.dontFlipBackfaceNormals ?? (effect !== null);
  const whiteNode = texture(white);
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
    mapBrdf: whiteNode,
    fog: createNeutralMapFogUniforms(),
    lightmap: {
      irradianceMap: whiteNode,
      shadowMap: whiteNode,
      shadowMask: uniform(new Vector4(1, 0, 0, 0)),
      lightmapScale: uniform(new Vector2(1, 1)),
      directionalMap: whiteNode,
    },
    sunDirection: uniform(new Vector3(0, 1, 0)),
    sunColor: uniform(new Vector3(1, 1, 1)),
    receivesSun: true,
    localLights: localLights.uniforms,
    foliageWindDirection: uniform(new Vector3(0, -1, 0)),
    foliageWindStrength: uniform(0.5),
    foliageProbes: bindFoliageProbes(probes),
    shadowHooks: {},
  };
  const pass: SurfacePass = {
    textures: scene.textures,
    materials: [{
      ...source, blend: null, twoSided, dontFlipBackfaceNormals, alpha: 'cutout',
      surfaceLayers: [{
        normalRoughness: 0, normalUv: [1, 0, 0, 0, 1, 0], normalUvSet: 1,
        occlusion: null, occlusionChannel: 'r', occlusionUv: [1, 0, 0, 0, 1, 0], occlusionUvSet: 1,
      }],
      response: { ...source.response!, effects: { foliage: effect, transmissive: transmissiveEffect } },
    }],
    texture: loadTex, white, fullMask: white, whiteOcclusion: new Set(),
    shared, reflective: true, clipping: null, grid: { origin: [0, 0, 0], step: [1, 1, 1] }, worldScale: 1, sky: false,
  };
  const surface = createSurfaceMaterial(batch, pass, 0);
  const wgsl = compileWgsl(surface.material);
  const meta = surface.material.userData['surfaceMeta'] as SurfaceMaterialMeta;
  surface.material.dispose();
  localLights.dispose();
  white.dispose();
  return {
    featureFlags: surface.featureFlags,
    meta,
    wgsl,
    probes,
    texture: loadTex,
    shared,
  };
}

describe('foliage surface TSL programs', () => {
  it('binds the authored response and analytic environment lobe on lightmapped cutouts and compiles to WGSL', () => {
    const { featureFlags, meta, wgsl, texture: loadTex } = compile('lightmap', foliage);
    expect(featureFlags).toMatchObject({
      MAP_KEEP_BACKFACE_NORMAL: true,
      MAP_BAKED_TRANSMISSIVE_SHADOWS: true,
      MAP_TRANSMISSIVE: true,
      MAP_LOCAL_REFLECTION: true,
    });
    expect(featureFlags).not.toHaveProperty('MAP_ENVIRONMENT_BRDF');
    expect(featureFlags).not.toHaveProperty('MAP_DIRECTIONAL_LIGHTMAP');
    expect(featureFlags).not.toHaveProperty('MAP_PIXEL_PROBES');
    expect(meta.surface.foliageShading.normalRoughnessValues).toEqual([1.2, 1.24, 1.5]);
    expect(loadTex).toHaveBeenCalledWith(0, false);
    expect(loadTex).toHaveBeenCalledWith(1, true);
    expect(wgsl.fragmentShader.length).toBeGreaterThan(200);
  });

  it('supports shared transmissive shading and non-flipped backface normals on non-foliage materials', () => {
    const complex = compile('probe', null, true, { transmissive, dontFlipBackfaceNormals: true });
    expect(complex.featureFlags).toMatchObject({
      MAP_KEEP_BACKFACE_NORMAL: true,
      MAP_TRANSMISSIVE: true,
      MAP_BAKED_TRANSMISSIVE_SHADOWS: true,
      MAP_PIXEL_PROBES: true,
    });
    expect(complex.featureFlags).not.toHaveProperty('MAP_FOLIAGE_SURFACE');
    expect(complex.wgsl.fragmentShader).toContain('textureLoad');

    const keepNormal = compile('probe', null, true, { transmissive: null, dontFlipBackfaceNormals: true });
    expect(keepNormal.featureFlags).toHaveProperty('MAP_KEEP_BACKFACE_NORMAL', true);
    expect(keepNormal.featureFlags).not.toHaveProperty('MAP_PIXEL_PROBES');
  });

  it('shares the renderer directional probe uniforms on probe-lit foliage', () => {
    const { featureFlags, probes, shared, wgsl } = compile('probe', foliage);
    expect(featureFlags).toHaveProperty('MAP_PIXEL_PROBES', true);
    expect(shared.foliageProbes).toBe(probes);
    expect(wgsl.fragmentShader).toContain('textureSampleLevel');
  });

  it('samples the probes along the reversed normal on back faces of other two-sided probe-lit surfaces', () => {
    const { featureFlags, wgsl } = compile('probe', null);
    expect(featureFlags).toHaveProperty('MAP_PIXEL_PROBES', true);
    expect(featureFlags).not.toHaveProperty('MAP_FOLIAGE_SURFACE');
    expect(wgsl.fragmentShader).toContain('textureLoad');
    expect(compile('probe', null, false).featureFlags).not.toHaveProperty('MAP_PIXEL_PROBES');
  });

  it('passes run-time local lights transmitted irradiance into foliage transmission', () => {
    const { featureFlags, wgsl } = compile('lightmap', foliage);
    expect(featureFlags).toHaveProperty('MAP_TRANSMISSIVE', true);
    expect(featureFlags).toHaveProperty('MAP_BAKED_LOCAL_LIGHTS', true);
    expect(wgsl.fragmentShader).toContain('textureLoad');
  });

  it('binds authored vertex AO and height together and leaves neutral material uniform-free', () => {
    const vertexLighting = [0.75, 1.5, -0.2, 2] as const;
    const surface = { ...foliage.surface!, vertexLighting };
    const authored = compile('lightmap', { ...foliage, surface });
    expect(authored.featureFlags).toHaveProperty('MAP_FOLIAGE_VERTEX_LIGHTING', true);
    expect(authored.meta.surface.foliageShading.vertexLightingValues).toBe(vertexLighting);
    expect(authored.wgsl.vertexShader).toContain('vMapFoliageHeightAlpha');

    const neutral = compile('lightmap', foliage);
    expect(neutral.featureFlags).not.toHaveProperty('MAP_FOLIAGE_VERTEX_LIGHTING');
    expect(neutral.meta.surface.foliageShading.vertexLighting).toBeNull();
  });

  it('leaves the directional lightmap path intact on other two-sided cutouts', () => {
    const { featureFlags, wgsl } = compile('lightmap', null);
    expect(featureFlags).toHaveProperty('MAP_DIRECTIONAL_LIGHTMAP', true);
    expect(featureFlags).not.toHaveProperty('MAP_LOCAL_REFLECTION');
    expect(featureFlags).not.toHaveProperty('MAP_FOLIAGE_SURFACE');
    expect(wgsl.fragmentShader).toContain('0.00760384');
  });
});
