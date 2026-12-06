import {
  Bone, BoxGeometry, BufferAttribute, DataArrayTexture, DataTexture, HalfFloatType, InstancedBufferAttribute,
  InstancedMesh, Matrix4, Mesh, PerspectiveCamera, RGFormat, Skeleton, SkinnedMesh, Texture,
} from 'three';
import { texture, uniform } from 'three/tsl';
import { WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { expect, it, vi } from 'vitest';

import type { SkinnedMaterial } from '../../data/playerAssetBinary';
import { createBakedLocalLightUniforms } from './mapLocalLights';
import type { MapSceneObjects } from './mapSceneObjects';
import { createMagazineMaterial } from './playerFigures';
import {
  createPlayerMaterial, playerLightingUniforms, setPlayerAtmosphere, setPlayerBakedLocalLights,
  viewmodelLightingUniforms, type PlayerNodeMaterial, type WeaponDisplayUniformNodes,
} from './playerMaterials';
import { isNodeMaterial } from './tslCommon';

const material: SkinnedMaterial = {
  texture: 0, normal: 1, normalRoughnessInBlue: false, roughnessMetalness: 2,
  metalnessRange: [0, 1], metalnessTransitionBias: 2, occlusion: 2, occlusionChannel: 'b',
  tint: [1, 1, 1], alpha: 'opaque', alphaCutoff: 0.5, additive: false, twoSided: false, metal: 'none', label: null,
};

function wgslRenderer(): WebGPURenderer {
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  (renderer as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasCompatibility = () => true;
  (renderer as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasFeature = () => true;
  const backend = renderer.backend as unknown as { renderer: unknown; device: unknown };
  backend.renderer = renderer;
  backend.device = { limits: { maxStorageBufferBindingSize: 134_217_728, maxUniformBufferBindingSize: 65_536 } };
  return renderer;
}

function compileWgsl(mat: PlayerNodeMaterial, skinned = false) {
  const geo = new BoxGeometry(1, 1, 1);
  let mesh: Mesh;
  if (skinned) {
    const count = geo.getAttribute('position').count;
    geo.setAttribute('skinIndex', new BufferAttribute(new Uint16Array(count * 4), 4));
    geo.setAttribute('skinWeight', new BufferAttribute(new Float32Array(count * 4).fill(0.25), 4));
    const sm = new SkinnedMesh(geo, mat);
    sm.bind(new Skeleton([new Bone()]));
    mesh = sm;
  } else {
    mesh = new Mesh(geo, mat);
  }
  const builder = new WGSLNodeBuilder(mesh, wgslRenderer()) as unknown as {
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

it('binds changing map light selections to world and viewmodel TSL materials and compiles to WGSL', () => {
  const world = playerLightingUniforms();
  const map = createBakedLocalLightUniforms([]);
  const variants = [undefined, viewmodelLightingUniforms()].map((viewmodel) => {
    const actor = createPlayerMaterial(material, () => new Texture(), world, undefined, viewmodel);
    expect(isNodeMaterial(actor)).toBe(true);
    expect(actor.playerFeatures.viewmodel).toBe(viewmodel !== undefined);
    const { vertexShader, fragmentShader } = compileWgsl(actor, true);
    expect(vertexShader).toContain('skinIndex');
    expect(fragmentShader).toContain('textureLoad');
    return { actor, fragmentShader };
  });
  expect(world.mapLocalLightCount.value).toBe(0);
  setPlayerBakedLocalLights(world, map.uniforms);
  map.uniforms.mapLocalLightCount.value = 3;
  expect(world.mapLocalLightData.value).toBe(map.uniforms.mapLocalLightData.value);
  expect(world.mapLocalLightCount.value).toBe(3);
  setPlayerBakedLocalLights(world, null);
  expect(world.mapLocalLightData.value).toBeNull();
  expect(world.mapLocalLightCount.value).toBe(0);
  for (const { actor } of variants) actor.dispose();
  map.dispose();
});

it('shares directional probes, samples packed surface in linear space, and compiles viewmodel sun shadow PCF', () => {
  const world = playerLightingUniforms();
  const eye = viewmodelLightingUniforms();
  const lookup = vi.fn(() => new Texture());
  const native = createPlayerMaterial(material, lookup, world, undefined, eye);
  expect(lookup.mock.calls).toEqual([[0, true], [1, false], [2, false]]);
  expect(native.playerFeatures.packedSurface).toBe(true);
  expect(native.playerFeatures.viewmodel).toBe(true);
  expect(native.playerLighting).toBe(world);
  expect(native.playerViewmodel).toBe(eye);

  const { fragmentShader } = compileWgsl(native, true);
  expect(fragmentShader).toContain('textureSampleCompare');
  expect(fragmentShader).toContain('dpdx');
  expect(fragmentShader).toContain('dpdy');
  native.dispose();
});

it('uses the authored weapon metalness transition and the map BRDF lookup', () => {
  const world = playerLightingUniforms();
  const weapon = createPlayerMaterial(
    { ...material, metalnessTransitionBias: 1.332 },
    () => new Texture(),
    world,
    undefined,
    undefined,
    true,
  );
  expect(weapon.playerFeatures.weapon).toBe(true);
  const { fragmentShader } = compileWgsl(weapon, false);
  expect(fragmentShader).toContain('0.984375');
  expect(fragmentShader).toContain('0.0078125');
  expect(fragmentShader).toContain('0.0476190485060215');

  const lut = new DataTexture(new Uint16Array(64 * 64 * 2), 64, 64, RGFormat, HalfFloatType);
  setPlayerAtmosphere(world, { environmentBrdf: lut } as unknown as MapSceneObjects);
  expect(world.brdfLut.value).toBe(lut);
  expect(world.nodes.brdfLut.value).toBe(lut);
  expect(world.hasPlayerBrdf.value).toBe(true);
  setPlayerAtmosphere(world, null);
  expect(world.brdfLut.value).toBeNull();
  expect(world.hasPlayerBrdf.value).toBe(false);
  lut.dispose();
  weapon.dispose();
});

it('binds authored holo and glitter sticker finishes on weapon materials and compiles to WGSL', () => {
  const lighting = playerLightingUniforms();
  const mask = new DataArrayTexture(new Uint8Array(4 * 4 * 3 * 4), 4, 4, 3);
  const spectrum = new DataArrayTexture(new Uint8Array(4 * 4 * 2 * 4), 4, 4, 2);

  const paper = createPlayerMaterial(material, () => new Texture(), lighting, undefined, undefined, true);
  const source = {
    ...material,
    stickerLayers: {
      data: mask,
      colour: spectrum,
      projectionSize: [4, 4] as const,
      finishes: [
        { kind: 'holo' as const, levelsBoost: [0.05, 0.6215, 0.85, 1] as const, sizeAndFit: [32, 16, 1 / 63, 1] as const },
        {
          kind: 'glitter' as const,
          flakeLayer: 2,
          colourSize: [16, 16] as const,
          levelsBoost: [0.02, 0.8, 0.9, 1.5] as const,
          sizeAndFit: [32, 32, 2.5, 1] as const,
        },
      ],
    },
  };
  const finish = createPlayerMaterial(source, () => new Texture(), lighting, undefined, undefined, true);
  const nonWeapon = createPlayerMaterial(source, () => new Texture(), lighting, undefined, undefined, false);

  expect(paper.playerFeatures.stickerFinish).toBe(false);
  expect(nonWeapon.playerFeatures.stickerFinish).toBe(false);
  expect(finish.playerFeatures.stickerFinish).toBe(true);

  const { fragmentShader } = compileWgsl(finish, false);
  expect(fragmentShader).toContain('textureSampleGrad');
  expect(fragmentShader).toContain('textureLoad');

  for (const actor of [paper, finish, nonWeapon]) actor.dispose();
  mask.dispose();
  spectrum.dispose();
});

it('compiles anisotropy, spherical anisotropy, skin scattering, eyes, StatTrak, NameTag, distance contrast and unlit to WGSL', () => {
  const lookup = vi.fn(() => new Texture());
  const lighting = playerLightingUniforms();

  const character = createPlayerMaterial({
    ...material,
    anisotropicGloss: 3,
    sphericalAnisotropy: [0, 1, 0, 0.5],
    skinScattering: { mask: 4, diffuseFalloff: 5, curvatureScale: 1.5, normalSoftness: [0.4, 0.3, 0.2] },
    sheen: [0.8, 0.7, 0.6, 0.5],
    distanceContrast: { averageAlbedo: [0.25, 0.25, 0.25], exposure: 0.4 },
    eyes: { albedo: 6, mask: 7, radius: 0.5, irisSize: 0.4, pupilSize: 0.15, hueShift: 0.1, saturation: 1, pointAtTarget: true, walleye: [0, 0] },
  }, lookup, lighting, undefined, undefined, false, {
    bones: [0, 0, 0],
    bind: [new Matrix4(), new Matrix4(), new Matrix4()],
  });
  expect(character.playerFeatures).toMatchObject({
    anisotropy: true,
    sphericalAnisotropy: true,
    skin: true,
    eyes: true,
    sheen: true,
    distanceContrast: true,
  });
  const charWgsl = compileWgsl(character, true);
  expect(charWgsl.fragmentShader).toContain('0.0254');
  expect(charWgsl.fragmentShader).toContain('400.0');
  character.dispose();

  const displayUniforms: WeaponDisplayUniformNodes = {
    statTrakCount: uniform(1337),
    nameTagText: texture(new Texture()),
    hasNameTagText: uniform(true),
  };
  const statTrak = createPlayerMaterial({ ...material, label: 'statTrak' }, () => new Texture(), lighting, displayUniforms, undefined, true);
  const nameTag = createPlayerMaterial({ ...material, label: 'nameTag' }, () => new Texture(), lighting, displayUniforms, undefined, true);
  const unlit = createPlayerMaterial({ ...material, unlit: true }, () => new Texture(), lighting);

  expect(compileWgsl(statTrak).fragmentShader.length).toBeGreaterThan(100);
  expect(compileWgsl(nameTag).fragmentShader.length).toBeGreaterThan(100);
  expect(compileWgsl(unlit).fragmentShader.length).toBeGreaterThan(50);

  statTrak.dispose();
  nameTag.dispose();
  unlit.dispose();
});

it('compiles discarded reload magazine TSL material cleanly to WGSL', () => {
  const mat = createMagazineMaterial();
  const geo = new BoxGeometry(1, 1, 1);
  geo.setAttribute('color', new BufferAttribute(new Float32Array(geo.getAttribute('position').count * 3).fill(1), 3));
  geo.setAttribute('magazineStyle', new InstancedBufferAttribute(new Float32Array(8), 2));
  const instanced = new InstancedMesh(geo, mat, 4);
  const builder = new WGSLNodeBuilder(instanced, wgslRenderer()) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    vertexShader: string;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  expect(builder.vertexShader).toContain('instanceIndex');
  expect(builder.fragmentShader).toContain('discard');
  instanced.dispose();
  geo.dispose();
  mat.dispose();
});
