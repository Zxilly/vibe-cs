import { ShaderLib, Texture, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';
import { describe, expect, it, vi } from 'vitest';

import { decodeMapScene, type MapMaterialEffects } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import { mapActorProbeUniforms } from './mapActorProbes';
import { bindFoliageProbes } from './mapFoliageShading';
import { createSurfaceMaterial, type SurfacePass } from './mapSceneMaterials';

const foliage: NonNullable<MapMaterialEffects['foliage']> = {
  noiseMap: null, wind: null,
  surface: { normalRoughness: [1.2, 1.24, 1.5] },
};

const transmissive: NonNullable<MapMaterialEffects['transmissive']> = {
  texture: 1, useAlbedo: false, disableShadows: true,
};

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
  const batch = { ...scene.batches[0]!, material: 0, overlay: false,
    light: new Uint8Array(4), lightmapUvs: lighting === 'lightmap' ? new Uint16Array(2) : null };
  const white = new Texture();
  const probes = mapActorProbeUniforms();
  const texture = vi.fn(() => white);
  const source = scene.materials[0]!;
  const transmissiveEffect = options.transmissive !== undefined ? options.transmissive : (effect === null ? null : transmissive);
  const dontFlipBackfaceNormals = options.dontFlipBackfaceNormals ?? (effect !== null);
  const pass: SurfacePass = {
    textures: scene.textures, materials: [{ ...source, blend: null, twoSided, dontFlipBackfaceNormals, alpha: 'cutout',
      surfaceLayers: [{ normalRoughness: 0, normalUv: [1, 0, 0, 0, 1, 0], normalUvSet: 1,
        occlusion: null, occlusionChannel: 'r', occlusionUv: [1, 0, 0, 0, 1, 0], occlusionUvSet: 1 }],
      response: { ...source.response!, effects: { foliage: effect, transmissive: transmissiveEffect } } }],
    texture, white, fullMask: white, whiteOcclusion: new Set(),
    uniforms: { ...bindFoliageProbes(probes), directionalMap: { value: white }, mapBrdf: { value: white },
      mapLocalLightData: { value: white } },
    reflective: true, clipping: null, grid: { origin: [0, 0, 0], step: [1, 1, 1] }, worldScale: 1, sky: false,
  };
  const { material } = createSurfaceMaterial(batch, pass, 0);
  const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
  material.onBeforeCompile(shader, null as unknown as WebGLRenderer);
  material.dispose();
  white.dispose();
  return { defines: material.defines, uniforms: shader.uniforms, fragment: shader.fragmentShader, probes, texture };
}

describe('foliage surface programs', () => {
  it('binds the authored response and analytic environment lobe on lightmapped cutouts', () => {
    const { defines, uniforms, texture } = compile('lightmap', foliage);
    expect(defines).toMatchObject({ MAP_KEEP_BACKFACE_NORMAL: '', MAP_BAKED_TRANSMISSIVE_SHADOWS: '',
      MAP_TRANSMISSIVE: '', MAP_LOCAL_REFLECTION: '' });
    expect(defines).not.toHaveProperty('MAP_ENVIRONMENT_BRDF');
    expect(defines).not.toHaveProperty('MAP_DIRECTIONAL_LIGHTMAP');
    expect(defines).not.toHaveProperty('MAP_PIXEL_PROBES');
    expect(uniforms['foliageNormalRoughness']?.value).toEqual([1.2, 1.24, 1.5]);
    expect(texture).toHaveBeenCalledWith(0, false);
    expect(texture).toHaveBeenCalledWith(1, true);
  });

  it('supports shared transmissive shading and non-flipped backface normals on non-foliage materials', () => {
    const complex = compile('probe', null, true, { transmissive, dontFlipBackfaceNormals: true });
    expect(complex.defines).toMatchObject({
      MAP_KEEP_BACKFACE_NORMAL: '', MAP_TRANSMISSIVE: '', MAP_BAKED_TRANSMISSIVE_SHADOWS: '', MAP_PIXEL_PROBES: '',
    });
    expect(complex.defines).not.toHaveProperty('MAP_FOLIAGE_SURFACE');
    expect(complex.fragment).toContain('sampleDirectionalActorProbe(mapWorldPosition(), -normal)');
    expect(complex.fragment).toContain('mapFoliageTransmission(albedo, normal, light.a, localTransmitted)');
    // A non-foliage two-sided surface that keeps its front normal without transmission keeps baked vertex light.
    const keepNormal = compile('probe', null, true, { transmissive: null, dontFlipBackfaceNormals: true });
    expect(keepNormal.defines).toHaveProperty('MAP_KEEP_BACKFACE_NORMAL');
    expect(keepNormal.defines).not.toHaveProperty('MAP_PIXEL_PROBES');
  });

  it('shares the renderer’s directional probe uniforms on probe-lit foliage', () => {
    const { defines, uniforms, fragment, probes } = compile('probe', foliage);
    expect(defines).toHaveProperty('MAP_PIXEL_PROBES');
    expect(uniforms['actorProbeBoxCount']).toBe(probes.actorProbeBoxCount);
    expect(fragment).toContain('sampleDirectionalActorProbe(mapWorldPosition(), -normal)');
  });

  it('samples the probes along the reversed normal on back faces of other two-sided probe-lit surfaces', () => {
    const { defines, fragment } = compile('probe', null);
    expect(defines).toHaveProperty('MAP_PIXEL_PROBES');
    expect(defines).not.toHaveProperty('MAP_FOLIAGE_SURFACE');
    const sampler = fragment.indexOf('vec4 sampleDirectionalActorProbe(');
    const probeLight = fragment.indexOf('vec4 mapPixelProbeLight(');
    expect(sampler).toBeGreaterThan(-1);
    expect(probeLight).toBeGreaterThan(sampler);
    expect(fragment.indexOf('if (gl_FrontFacing) return baked;', probeLight)).toBeGreaterThan(probeLight);
    expect(fragment).toContain('return mapPixelProbeLight(mapLighting(), normal);');
    expect(fragment).toContain('vec4 light = mapSurfaceLighting(normal);');
    expect(compile('probe', null, false).defines).not.toHaveProperty('MAP_PIXEL_PROBES');
  });

  it('passes the run-time lights’ transmitted light into the foliage transmission', () => {
    const { defines, fragment } = compile('lightmap', foliage);
    expect(defines).toHaveProperty('MAP_TRANSMISSIVE');
    expect(defines).toHaveProperty('MAP_BAKED_LOCAL_LIGHTS');
    const localLights = fragment.indexOf('void mapBakedLocalLights(');
    expect(localLights).toBeGreaterThan(-1);
    expect(fragment.indexOf('transmitted += colour.rgb * cookie', localLights)).toBeGreaterThan(localLights);
    expect(fragment).toContain('mapFoliageTransmission(albedo, normal, light.a, localTransmitted)');
  });

  it('binds authored vertex AO and height together and leaves the neutral material uniform-free', () => {
    const vertexLighting = [0.75, 1.5, -0.2, 2] as const;
    const surface = { ...foliage.surface!, vertexLighting };
    const authored = compile('lightmap', { ...foliage, surface });
    expect(authored.defines).toHaveProperty('MAP_FOLIAGE_VERTEX_LIGHTING');
    expect(authored.uniforms['foliageVertexLighting']?.value).toBe(vertexLighting);
    const neutral = compile('lightmap', foliage);
    expect(neutral.defines).not.toHaveProperty('MAP_FOLIAGE_VERTEX_LIGHTING');
    expect(neutral.uniforms).not.toHaveProperty('foliageVertexLighting');
  });

  it('leaves the directional lightmap path intact on other two-sided cutouts', () => {
    const { defines } = compile('lightmap', null);
    expect(defines).toHaveProperty('MAP_DIRECTIONAL_LIGHTMAP');
    expect(defines).not.toHaveProperty('MAP_LOCAL_REFLECTION');
    expect(defines).not.toHaveProperty('MAP_FOLIAGE_SURFACE');
  });
});
