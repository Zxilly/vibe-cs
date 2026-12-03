import { Texture } from 'three';
import { expect, it } from 'vitest';

import { decodeMapScene, type MapDetail } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import { bindSurfaceMaps, surfaceResponseShader } from './mapSurfaceResponse';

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
