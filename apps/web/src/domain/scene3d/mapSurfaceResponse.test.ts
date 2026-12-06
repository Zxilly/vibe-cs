import { BoxGeometry, Data3DTexture, DataTexture, Mesh, PerspectiveCamera, Texture, Vector3, Vector4 } from 'three';
import { Fn, cameraPosition, normalize, normalWorld, positionWorld, texture, uniform, uv, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { expect, it } from 'vitest';

import { decodeMapScene, type MapDetail, type MapMaterialEffects } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import { tslFoliageWindOffset } from './mapFoliageWindShader';
import {
  bindSurfaceMaps, tslHeightmapPom, tslMapParallax,
} from './mapSurfaceResponse';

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

it('shares one normal texture node across separately mapped layers', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches[0]!;
  const base = scene.materials[batch.material]!;
  const layer = { ...base.surfaceLayers[0]!, normalRoughness: 5, occlusion: null };
  const uploaded: number[] = [];
  const bound = bindSurfaceMaps(
    { ...base, surfaceLayers: [layer, { ...layer, normalUvSet: 2 }] },
    batch,
    (index) => { uploaded.push(index); return new Texture(); },
    new Set(),
  );
  expect(uploaded.filter((index) => index === 5)).toHaveLength(1);
  expect(bound.layers).toHaveLength(2);
  expect(bound.layers[0]!.normalNode).toBe(bound.layers[1]!.normalNode);
  expect(bound.layers[1]!.normalUvSet).toBe(2);
  expect(bound.needsSecondUv).toBe(true);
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
  const bound = bindSurfaceMaps(
    { ...base, blend: { ...blend, layers }, surfaceLayers: [normal, normal] },
    batch,
    () => new Texture(),
    new Set(),
  );

  expect(bound.environmentAo).not.toBeNull();
  expect(bound.layerSurface).not.toBeNull();
  expect(bound.layerSurface?.compositionValues).toEqual([4.373, 0.559, 0.25, 0.95, 0, 1, 0, 1]);
  expect(bound.layerSurface?.bevel?.shapeValues).toEqual([0.3, 0.1, 0.12, 2, 0, 1, 0, 0]);
  expect(bound.layerSurface?.bevel?.curveValues).toEqual([1, 0.5, 0.7, 0, 0, 0]);
});

it('binds linear microdetail, folds projected normals by layer, and shares a repeated detail sheet', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches.find(({ material }) => material === 10)!;
  const base = scene.materials[batch.material]!;
  const detail = base.response!.detail[0]!;
  const uploaded: [number, boolean][] = [];
  const bound = bindSurfaceMaps({
    ...base,
    response: {
      ...base.response!,
      detail: [{ ...detail, uvSet: 0 }, { ...detail, layer: 1, uvSet: 2 }],
    },
  }, batch, (index, srgb) => { uploaded.push([index, srgb]); return new Texture(); }, new Set());

  expect(uploaded).toEqual([[detail.normal, false]]);
  expect(bound.needsProjected).toBe(true);
  expect(bound.needsSecondUv).toBe(true);
  expect(bound.surfaceLayerCount).toBe(2);
  expect(bound.details[0]!.normalNode).toBe(bound.details[1]!.normalNode);
});

it('honors authored overlay, mod2x, and lightmapped detail modes with masks and UV sets', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches[0]!;
  const base = scene.materials[batch.material]!;
  const detail: MapDetail = {
    layer: 0, color: 12, normal: null, mask: 13, mode: 'overlay', uv: [4, 0, 0, 0, 4, 0],
    uvSet: 1, maskUvSet: 2, strength: 1, blendFactor: 0.45, blendToFull: 0.1, gamma22: true, tint: [0.7, 0.8, 0.9],
  };

  const overlay = bindSurfaceMaps(
    { ...base, response: { ...base.response!, detail: [detail] } },
    batch,
    () => new Texture(),
    new Set(),
  );
  expect(overlay.details[0]!.mode).toBe(2);
  expect(overlay.details[0]!.maskNode).not.toBeNull();
  expect(overlay.details[0]!.maskUvSet).toBe(2);
  expect(overlay.details[0]!.gamma22).toBe(true);

  const mod2x = bindSurfaceMaps(
    { ...base, response: { ...base.response!, detail: [{ ...detail, mode: 'mod2x' }] } },
    batch,
    () => new Texture(),
    new Set(),
  );
  expect(mod2x.details[0]!.mode).toBe(1);

  const lightmapped = bindSurfaceMaps(
    { ...base, response: { ...base.response!, detail: [{ ...detail, mode: 'lightmapped' }] } },
    batch,
    () => new Texture(),
    new Set(),
  );
  expect(lightmapped.details[0]!.mode).toBe(3);
  expect(lightmapped.details[0]!.tint?.value.toArray()).toEqual([0.7, 0.8, 0.9]);
});

it('binds sRGB self-illumination mask independently of lighting and selects available second UV set', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches[0]!;
  const base = scene.materials[0]!;
  const effects: MapMaterialEffects = {
    selfIllum: {
      maskTexture: 15, tint: [0.5, 1, 0.25], brightness: 2.5, scale: 2,
      albedoFactor: 0.8, scrollSpeed: [0.2, -0.1], useSecondaryUv: true,
    },
  };
  const data = { ...base, response: { ...base.response!, effects } };
  const uploaded: [number, boolean][] = [];
  const loadTex = (index: number, srgb: boolean) => { uploaded.push([index, srgb]); return new Texture(); };
  const unlit = { ...batch, light: null, lightmapUvs: null, uvs2: null };

  const bound = bindSurfaceMaps(data, unlit, loadTex, new Set());
  expect(uploaded).toEqual([[15, true]]);
  expect(bound.selfIllum?.useSecondaryUv).toBe(false);
  expect(bound.selfIllum?.levels.value.toArray()).toEqual([0.8, 2, 2.5]);

  const secondUv = bindSurfaceMaps(
    data,
    { ...unlit, uvs2: { origin: [0, 0], step: [1, 1], data: new Uint16Array() } },
    loadTex,
    new Set(),
  );
  expect(secondUv.selfIllum?.useSecondaryUv).toBe(true);
  expect(secondUv.needsSecondUv).toBe(true);
});

it('uses foliage albedo without uploading transmission sheet and compiles sway wind to WGSL', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = { ...scene.batches[0]!, colors: new Uint8Array([255, 128, 255, 255]) };
  const base = { ...scene.materials[0]!, surfaceLayers: [] };
  const effects: MapMaterialEffects = {
    foliage: {
      noiseMap: 13, wind: { mode: 'sway', sway: [0.25, 1, 1, 1], flutter: [0.25, 1, 1, 1] },
    },
    transmissive: { texture: 12, useAlbedo: true },
  };
  const uploaded: number[] = [];
  const volume = new Data3DTexture(new Uint8Array(4), 1, 1, 1);
  const data = { ...base, response: { ...base.response!, detail: [], effects } };
  const bound = bindSurfaceMaps(
    data,
    batch,
    (index) => { uploaded.push(index); return new Texture(); },
    new Set(),
    { windVolume: (index) => { uploaded.push(index); return volume; } },
  );
  expect(uploaded).toEqual([13]);
  expect(bound.foliageShading.transmissive?.useAlbedo).toBe(true);
  expect(bound.foliageWind?.mode).toBe('sway');

  const mat = new MeshBasicNodeMaterial();
  mat.fragmentNode = Fn(() => {
    const off = tslFoliageWindOffset(positionWorld, vec4(0.8, 0.5, 0.7, 1.0), bound.foliageWind!);
    return vec4(off, 1.0);
  })();
  const wgsl = compileWgsl(mat);
  expect(wgsl.fragmentShader).toContain('0.314');
  mat.dispose();

  const withoutVolume = bindSurfaceMaps(data, batch, () => new Texture(), new Set());
  expect(withoutVolume.foliageWind).toBeNull();
  volume.dispose();
});

it('binds linear shoreline foam and debris normals and only enables caustics over a captured opaque scene', () => {
  const scene = decodeMapScene(mockMapScene());
  const batch = scene.batches.find(({ material }) => material === 13)!;
  const base = scene.materials[batch.material]!;
  const effects: MapMaterialEffects = {
    waterFoamCaustics: {
      foamTexture: 7, debrisNormalTexture: 8, causticsEnabled: true, causticsStrength: 7,
      foamScale: 100, foamDepth: 0.1, foamRange: [0, 1], foamColor: [0.6, 0.6, 0.6], foamWobble: 1,
      debrisNormalStrength: 1, causticUvScale: 1.2, causticDistortion: 0.4, causticSharpness: 1,
      causticDepthFalloff: 100, causticShadowCutoff: 0.2, causticsTint: [0.47, 0.58, 0.57],
    },
  };
  const data = { ...base, response: { ...base.response!, effects } };
  const uploads: [number, boolean][] = [];
  const bound = bindSurfaceMaps(
    data,
    batch,
    (index, srgb) => { uploads.push([index, srgb]); return new Texture(); },
    new Set(),
    { hasWaterDebris: true, hasWaterOpaqueScene: true },
  );
  expect(uploads).toEqual([[7, false], [8, false]]);
  expect(bound.waterEffects?.foam).not.toBeNull();
  expect(bound.waterEffects?.debrisNormal).not.toBeNull();
  expect(bound.waterEffects?.caustics?.waterCausticLight.value.toArray()).toEqual([7, 0.2]);

  const fallback = bindSurfaceMaps(data, batch, () => new Texture(), new Set());
  expect(fallback.waterEffects?.caustics).toBeNull();
  expect(fallback.waterEffects?.debrisNormal).toBeNull();
});

it('compiles TSL steep heightmap POM (with mapPomStrength) and dual-layer window parallax to WGSL', () => {
  const tex = new DataTexture(new Uint8Array([128, 128, 128, 255]), 1, 1);
  const texNode = texture(tex);
  const pomStrength = uniform(1.0);
  const mat = new MeshBasicNodeMaterial();
  mat.fragmentNode = Fn(() => {
    const viewDir = normalize(cameraPosition.sub(positionWorld));
    const pomUv = tslHeightmapPom({
      uvNode: uv(),
      worldPosNode: positionWorld,
      normalWorldNode: normalWorld,
      viewDirWorldNode: viewDir,
      pomStrengthNode: pomStrength,
      sampleHeightGrad: (u, gx, gy) => texNode.sample(u).grad(gx, gy).r,
    });
    const parallax = tslMapParallax(
      texNode.sample(pomUv).rgb,
      pomUv,
      pomUv,
      normalWorld,
      positionWorld,
      viewDir,
      {
        mapParallaxMaskTexture: texNode,
        mapParallaxLayer1: texNode,
        mapParallaxLayer2: texNode,
        mapParallaxShape0: uniform(new Vector4(0.1, 0.05, 0, 2)),
        mapParallaxShape1: uniform(new Vector4(0.2, 0.08, 0, 3)),
        mapParallaxTint0: uniform(new Vector3(1, 1, 1)),
        mapParallaxTint1: uniform(new Vector3(1, 0.9, 0.8)),
        mapParallaxFresnel: uniform(2.0),
      },
    );
    return vec4(parallax.color.add(parallax.emission), 1.0);
  })();

  const wgsl = compileWgsl(mat);
  expect(wgsl.fragmentShader).toContain('textureSampleGrad');
  expect(wgsl.fragmentShader).toContain('textureSampleBias');
  mat.dispose();
  tex.dispose();
});
