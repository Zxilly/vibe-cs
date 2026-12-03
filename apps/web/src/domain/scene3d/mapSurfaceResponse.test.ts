import { Data3DTexture, Texture } from 'three';
import { expect, it } from 'vitest';

import { decodeMapScene, type MapDetail, type MapMaterialEffects } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import { FRAGMENT_COMPOSITES } from './mapSceneShaders';
import { bindSurfaceMaps, surfaceResponseShader } from './mapSurfaceResponse';

it('declares one sampler for a normal texture shared across separately mapped layers', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches[0]!;
  const base = scene.materials[batch.material]!;
  const layer = { ...base.surfaceLayers[0]!, normalRoughness: 5, occlusion: null };
  const defines = {};
  const uploaded: number[] = [];
  bindSurfaceMaps({ ...base, surfaceLayers: [layer, { ...layer, normalUvSet: 2 }] },
    batch, (index) => { uploaded.push(index); return new Texture(); }, new Set(), defines);
  const shader = surfaceResponseShader(defines);
  expect(uploaded.filter((index) => index === 5)).toHaveLength(1);
  expect(shader).toContain('texture2D(normalRoughness0, uv0)');
  expect(shader).toContain('texture2D(normalRoughness0, uv1)');
  expect(shader).not.toContain('uniform sampler2D normalRoughness1;');
});

it('binds authored environment composition and bevel on the upper layer', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches.find(({ material }) => scene.materials[material]!.blend?.kind === 'height')!;
  const base = scene.materials[batch.material]!;
  const blend = base.blend!;
  if (blend.kind !== 'height') throw new Error('Expected a height blend fixture');
  const [first, second] = blend.layers;
  const layers = [first!, {
    ...second!,
    occlusion: { levels: [0, 0.5, 1], combine: 0, replace: 1 },
    surface: {
      composition: [4.373, 0.559, 0.25, 0.95],
      bevel: { spread: 0.3, softness: 0.1, offset: 0.12, strength: 2, curve: 1, layerAmount: [0.5, 0.7] },
    },
  }] as const;
  const normal = { ...scene.materials[0]!.surfaceLayers[0]!, normalRoughness: 5 };
  const defines = {};
  const uniforms = bindSurfaceMaps({ ...base, blend: { ...blend, layers }, surfaceLayers: [normal, normal] },
    batch, () => new Texture(), new Set(), defines);

  expect(defines).toMatchObject({ MAP_ENVIRONMENT_AO: '', MAP_LAYER_SURFACE: '', MAP_LAYER_BEVEL: '' });
  expect(uniforms['layerComposition']?.value).toEqual([4.373, 0.559, 0.25, 0.95, 0, 1, 0, 1]);
  expect(uniforms['bevelShape']?.value).toEqual([0.3, 0.1, 0.12, 2, 0, 1, 0, 0]);
  expect(uniforms['bevelCurveAndAmount']?.value).toEqual([1, 0.5, 0.7, 0, 0, 0]);
  expect(surfaceResponseShader(defines)).toContain('combineLayerSurface(0, normal, layerNormal1');
});

it('binds linear microdetail, folds projected normals by layer, and shares a repeated detail sheet', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches.find(({ material }) => material === 10)!;
  const base = scene.materials[batch.material]!;
  const detail = base.response!.detail[0]!;
  const defines: Record<string, string | number> = { MAP_DIRECTIONAL_LIGHTMAP: '' };
  const uploaded: [number, boolean][] = [];
  const uniforms = bindSurfaceMaps({
    ...base, response: {
      ...base.response!,
      detail: [{ ...detail, uvSet: 0 }, { ...detail, layer: 1, uvSet: 2 }],
    },
  }, batch, (index, srgb) => { uploaded.push([index, srgb]); return new Texture(); }, new Set(), defines);
  expect(uploaded).toEqual([[detail.normal, false]]);
  expect(uniforms).toHaveProperty('detailTexture0');
  expect(defines).toMatchObject({ MAP_SURFACE_PROJECTED: '', MAP_SECOND_UV: '', MAP_SURFACE_LAYERS: 2 });
  const shader = surfaceResponseShader(defines);
  expect(shader).toContain('mapProjectedDetail(detailTexture0, normal');
  expect(shader).toContain('surfaceCoord(vSurfaceUv.zw, detailRows1)');
  expect(shader).toContain('normalize(layerNormal0 + detailWorld0 - normal)');
  expect(shader).toContain('mappedNormal * mapTangentFrame(vSurfaceUv.xy');
});

it('honors authored overlay and mod2x albedo with the detail mask and separate UV sets', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches[0]!;
  const base = scene.materials[batch.material]!;
  const detail: MapDetail = {
    layer: 0, color: 12, normal: null, mask: 13, mode: 'overlay', uv: [4, 0, 0, 0, 4, 0],
    uvSet: 1, maskUvSet: 2, strength: 1, blendFactor: 0.45, blendToFull: 0.1, gamma22: true, tint: [1, 1, 1],
  };
  const shader = (mode: MapDetail['mode']) => {
    const defines = {};
    bindSurfaceMaps({ ...base, response: { ...base.response!, detail: [{ ...detail, mode }] } },
      batch, () => new Texture(), new Set(), defines);
    return surfaceResponseShader(defines);
  };
  expect(shader('overlay')).toContain('texture2D(detailTexture1, vSurfaceUv.zw).r');
  expect(shader('overlay')).toContain('mapDetailOverlay(albedo, texture2D(detailTexture0, detailUv0).rgb, true)');
  expect(shader('mod2x')).toContain('albedo * (texture2D(detailTexture0, detailUv0).rgb * 1.9922)');
});


it('blends the lightmappedgeneric detail colors and strengths independently', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches.find(({ material }) => material === 11)!;
  const base = scene.materials[batch.material]!;
  const detail = scene.materials[0]!.response!.detail[0]!;
  const defines = {};
  bindSurfaceMaps({ ...base, response: {
    ...base.response!, detail: [detail, { ...detail, layer: 1, color: 10, tint: [0.7, 0.8, 0.9] }],
  } }, batch, () => new Texture(), new Set(), defines);
  const shader = surfaceResponseShader(defines);
  expect(shader).toContain('texture2D(detailTexture1, detailUv1).rgb * detailTint1');
  expect(shader).toContain('mix(lightmappedDetail0, lightmappedDetail1, surfaceWeights.y)');
  expect(shader).toContain('mix(detailBlend0.x, detailBlend1.x, surfaceWeights.y)');
});

it('binds the sRGB self-illumination mask independently of lighting and selects an available second UV set', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches[0]!;
  const base = scene.materials[0]!;
  const effects: MapMaterialEffects = {
    selfIllum: { maskTexture: 15, tint: [0.5, 1, 0.25], brightness: 2.5, scale: 2,
      albedoFactor: 0.8, scrollSpeed: [0.2, -0.1], useSecondaryUv: true },
  };
  const data = { ...base, response: { ...base.response!, effects } };
  const uploaded: [number, boolean][] = [];
  const texture = (index: number, srgb: boolean) => { uploaded.push([index, srgb]); return new Texture(); };
  const unlit = { ...batch, light: null, lightmapUvs: null, uvs2: null };
  const defines = {};
  const uniforms = bindSurfaceMaps(data, unlit, texture, new Set(), defines);
  expect(uploaded).toEqual([[15, true]]);
  expect(defines).toEqual({ MAP_SELF_ILLUM: '' });
  expect(uniforms['selfIllumLevels']?.value).toEqual([0.8, 2, 2.5]);
  const secondUv = {};
  bindSurfaceMaps(data, { ...unlit, uvs2: { origin: [0, 0], step: [1, 1], data: new Uint16Array() } },
    texture, new Set(), secondUv);
  expect(secondUv).toMatchObject({ MAP_SELF_ILLUM_UV2: '', MAP_SECOND_UV: '' });
});

it('uses foliage albedo without uploading a transmission sheet and binds authored volume wind when available', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = { ...scene.batches[0]!, colors: new Uint8Array([255, 128, 255, 255]) };
  const base = { ...scene.materials[0]!, surfaceLayers: [] };
  const effects: MapMaterialEffects = {
    foliage: { transmissiveTexture: 12, useAlbedoForTransmissive: true, backfaceNdotl: true,
      noiseMap: 13, wind: { mode: 'sway', sway: [0.25, 1, 1, 1], flutter: [0.25, 1, 1, 1] } },
  };
  const defines = {};
  const uploaded: number[] = [];
  const volume = new Data3DTexture();
  const data = { ...base, response: { ...base.response!, detail: [], effects } };
  const uniforms = bindSurfaceMaps(data, batch, (index) => { uploaded.push(index); return new Texture(); },
    new Set(), defines, (index) => { uploaded.push(index); return volume; });
  expect(uploaded).toEqual([13]);
  expect(defines).toMatchObject({
    MAP_FOLIAGE_TRANSMISSIVE: '', MAP_FOLIAGE_TRANSMISSIVE_ALBEDO: '', MAP_FOLIAGE_WIND: '', MAP_FOLIAGE_SWAY: '',
  });
  expect(uniforms['foliageWindNoise']?.value).toBe(volume);
  const defaultDefines = {};
  bindSurfaceMaps(data, batch, () => new Texture(), new Set(), defaultDefines);
  expect(defaultDefines).not.toHaveProperty('MAP_FOLIAGE_WIND');
});

it('binds linear shoreline foam and debris normals and only enables caustics over a captured opaque scene', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches.find(({ material }) => material === 13)!;
  const base = scene.materials[batch.material]!;
  const effects: MapMaterialEffects = {
    waterFoamCaustics: { foamTexture: 7, debrisNormalTexture: 8, causticsEnabled: true, causticsStrength: 7,
      foamScale: 100, foamDepth: 0.1, foamRange: [0, 1], foamColor: [0.6, 0.6, 0.6], foamWobble: 1,
      debrisNormalStrength: 1, causticUvScale: 1.2, causticDistortion: 0.4, causticSharpness: 1,
      causticDepthFalloff: 100, causticShadowCutoff: 0.2, causticsTint: [0.47, 0.58, 0.57] },
  };
  const data = { ...base, response: { ...base.response!, effects } };
  const defines = { MAP_WATER: '', MAP_WATER_DEBRIS: '', MAP_WATER_OPAQUE_SCENE: '' };
  const uploads: [number, boolean][] = [];
  const uniforms = bindSurfaceMaps(data, batch, (index, srgb) => { uploads.push([index, srgb]); return new Texture(); },
    new Set(), defines);
  expect(uploads).toEqual([[7, false], [8, false]]);
  expect(defines).toMatchObject({ MAP_WATER_FOAM: '', MAP_WATER_DEBRIS_NORMAL: '', MAP_WATER_CAUSTICS: '' });
  expect(uniforms['waterCausticLight']?.value).toEqual([7, 0.2]);
  const fallback = { MAP_WATER: '' };
  bindSurfaceMaps(data, batch, () => new Texture(), new Set(), fallback);
  expect(fallback).not.toHaveProperty('MAP_WATER_CAUSTICS');
  expect(fallback).not.toHaveProperty('MAP_WATER_DEBRIS_NORMAL');
});

it('uses the authored clear-water and debris reflectance in the fancy water pass', () => {
  expect(FRAGMENT_COMPOSITES).toContain('float r = mix(waterGlint.x, waterGlint.w, debrisWeight);');
  expect(FRAGMENT_COMPOSITES).toContain('r + (1.0 - r) * pow(1.0 - noV, waterGlint.y)');
  expect(FRAGMENT_COMPOSITES).toContain('waterMirror(noV, debrisWeight, opacity, foam)');
});

it('attenuates fancy water refraction against the displaced scene depth before sampling color', () => {
  expect(FRAGMENT_COMPOSITES).toContain('float displaced = waterDepthAt(screenUv + offset);');
  expect(FRAGMENT_COMPOSITES).toContain('max(surfaceVs + displaced, 0.0) * waterBody.z');
  expect(FRAGMENT_COMPOSITES).toContain('vec2 refractionUv = screenUv + offset;');
});
