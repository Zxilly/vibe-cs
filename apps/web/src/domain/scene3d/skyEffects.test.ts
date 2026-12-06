import {
  AdditiveBlending, BoxGeometry, ClampToEdgeWrapping, DepthTexture, DoubleSide, FrontSide, Group,
  Mesh, MirroredRepeatWrapping, NoColorSpace, NormalBlending, PerspectiveCamera, SRGBColorSpace,
  Vector2, Vector3, Vector4, type BufferGeometry,
} from 'three';
import { Fn, positionLocal, uniform, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import type { AssetTexture } from '../../data/assetContainer';
import {
  bindCubeTextureNode, createNeutralMapFogUniforms, mapFogWorldToCube,
} from './mapAtmosphereShader';
import {
  SkyEffectsRenderer, tslSkyBackdropRadiance, type SkyEffectLayer, type SkyEffectLayerMeta,
} from './skyEffects';
import { isNodeMaterial } from './tslCommon';

function compileWgsl(mesh: Mesh<BufferGeometry, MeshBasicNodeMaterial>): { vertexShader: string; fragmentShader: string } {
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
  return { vertexShader: builder.vertexShader, fragmentShader: builder.fragmentShader };
}

it('maps Three Y to the cubemap vertical axis and combines entity yaw with material turns', () => {
  const rotation = mapFogWorldToCube(180, 0.25);
  expect(new Vector3(0, 1, 0).applyMatrix3(rotation).toArray()).toEqual([0, 0, 1]);
  const forward = new Vector3(1, 0, 0).applyMatrix3(rotation);
  expect(forward.x).toBeCloseTo(0);
  expect(forward.y).toBeCloseTo(-1);
  expect(forward.z).toBe(0);
});

it('compiles tslSkyBackdropRadiance cleanly to WGSL', () => {
  const material = new MeshBasicNodeMaterial();
  material.fragmentNode = Fn(() => {
    const rad = tslSkyBackdropRadiance(positionLocal, {
      skyCube: bindCubeTextureNode(null),
      skyIntensity: uniform(new Vector3(1, 1, 1)),
      skyBackdrop: uniform(new Vector3(0.25, 0.05, 1.2)),
      skyYaw: uniform(new Vector2(1, 0)),
    });
    return vec4(rad, 1.0);
  })();
  const m = new Mesh(new BoxGeometry(1, 1, 1), material);
  const wgsl = compileWgsl(m);
  expect(wgsl.fragmentShader).toContain('6.283185');
  m.geometry.dispose();
  material.dispose();
});

function layer(params: Partial<SkyEffectLayer['params']> = {}): SkyEffectLayer {
  return {
    material: 'clouds.vmat',
    positions: [[1, 2, 3], [4, 5, 6], [7, 8, 10]],
    normals: [[0, 1, 0], [0, 1, 0], [0, 1, 0]],
    uvs: [[0, 0], [1, 0], [1, 1]],
    tints: [[255, 127, 63, 31], [255, 255, 255, 255], [255, 255, 255, 255]],
    triangles: [[0, 1, 2]],
    renderOrder: 4,
    params: {
      colorTexture: 'glow.vtex',
      masks: [
        { texture: 'shape.vtex', panSpeed: [-0.002, 0.004], scale: [5, 6] },
        { texture: 'noise.vtex', panSpeed: [0, 0.001], scale: [1, 1.5] },
        { texture: 'noise.vtex', panSpeed: [-0.01, 0.01], scale: [5, 5] },
      ],
      tintMask: null,
      address: ['clamp', 'mirror'],
      colorScroll: [0.02, -0.01],
      colorBoost: 1.5,
      colorTint: [0.5, 0.5, 0.5],
      opacityScale: 0.7,
      fresnel: { min: 0.1, max: 0.9, falloff: 1.1 },
      fresnelExponent: 2.5,
      fade: { min: 0.7, max: 0.3, falloff: 2 },
      fadeDistance: 210,
      blend: 'translucent',
      fogEnabled: false,
      twoSided: false,
      flipBackfaceNormals: false,
      depthTest: true,
      depthFeather: null,
      ...params,
    },
  };
}

function textureAsset(): AssetTexture {
  return { encoding: 'rgba8', mips: [{ width: 1, height: 1, data: new Uint8Array([255, 255, 255, 255]) }] };
}

function meshOf(renderer: SkyEffectsRenderer, index = 0): Mesh<BufferGeometry, MeshBasicNodeMaterial> {
  return renderer.root.children[index] as Mesh<BufferGeometry, MeshBasicNodeMaterial>;
}

function metaOf(material: MeshBasicNodeMaterial): SkyEffectLayerMeta {
  return material.userData['skyEffect'] as SkyEffectLayerMeta;
}

describe('SkyEffectsRenderer (WebGPU NodeMaterial + TSL)', () => {
  it('places the prefab geometry in the sky camera basis, keeps Source UVs/winding, and compiles to WGSL', () => {
    const renderer = new SkyEffectsRenderer({ layers: [layer()] }, { texture: textureAsset });
    const m = meshOf(renderer);
    const { geometry, material, name, renderOrder } = m;
    expect(name).toBe('clouds.vmat');
    expect(renderOrder).toBe(4);
    expect(Array.from(geometry.attributes.position!.array)).toEqual([1, 3, -2, 4, 6, -5, 7, 10, -8]);
    expect(Array.from(geometry.attributes.normal!.array)).toEqual([0, 0, -1, 0, 0, -1, 0, 0, -1]);
    expect(Array.from(geometry.attributes.uv!.array)).toEqual([0, 0, 1, 0, 1, 1]);
    expect(Array.from(geometry.index!.array)).toEqual([0, 1, 2]);
    expect(geometry.attributes.effectTint!.normalized).toBe(true);
    expect(Array.from(geometry.attributes.effectTint!.array).slice(0, 4)).toEqual([255, 127, 63, 31]);
    expect(isNodeMaterial(material)).toBe(true);
    expect(material.side).toBe(FrontSide);
    const wgsl = compileWgsl(m);
    expect(wgsl.vertexShader).toContain('effectTint');
    expect(wgsl.fragmentShader.length).toBeGreaterThan(200);
    renderer.dispose();
  });

  it('uses one absolute clock, three independent UV transforms, and linear masks', () => {
    const load = vi.fn(textureAsset);
    const renderer = new SkyEffectsRenderer({ layers: [layer(), layer()] }, { texture: load });
    const u0 = metaOf(meshOf(renderer, 0).material);
    const u1 = metaOf(meshOf(renderer, 1).material);
    expect(load.mock.calls).toEqual([['glow.vtex', 'color'], ['shape.vtex', 'mask'], ['noise.vtex', 'mask']]);
    expect(u0.colorTexture.value).toMatchObject({ colorSpace: SRGBColorSpace, wrapS: ClampToEdgeWrapping, wrapT: MirroredRepeatWrapping });
    expect(u0.mask1.value.colorSpace).toBe(NoColorSpace);
    expect(u0.mask2.value).toBe(u0.mask3.value);
    expect(u0.mask2.value).toBe(u1.mask2.value);
    expect(u0.effectSeconds).toBe(u1.effectSeconds);
    expect(u0.maskScales.flatMap((s) => s.value.toArray())).toEqual([5, 6, 1, 1.5, 5, 5]);
    expect(u0.maskPans.flatMap((s) => s.value.toArray())).toEqual([-0.002, 0.004, 0, 0.001, -0.01, 0.01]);
    expect(u0.colorScroll.value.toArray()).toEqual([0.02, -0.01]);
    expect(u0.colorTint.value.r).toBeCloseTo(0.214, 3);
    expect((u0.tintMask.value.image as { data: Uint8Array }).data).toEqual(new Uint8Array([255, 255, 255, 255]));
    for (const time of [24.125, 24.125, -1, 7, 24.125]) {
      renderer.update(time);
      expect(u0.effectSeconds.value).toBe(time);
    }
    renderer.dispose();
  });

  it('selects alpha or additive HDR blending, uses authored fades and fog inputs, and compiles to WGSL', () => {
    const fog = createNeutralMapFogUniforms();
    fog.mapFogWorldScale.value = 16;
    const renderer = new SkyEffectsRenderer({
      layers: [layer(), layer({ blend: 'additive', colorBoost: 156.652, fogEnabled: true, twoSided: true, flipBackfaceNormals: true })],
    }, { texture: textureAsset, fog });
    const normal = meshOf(renderer, 0);
    const additive = meshOf(renderer, 1);
    expect(normal.material).toMatchObject({ blending: NormalBlending, transparent: true, depthTest: true, depthWrite: false, toneMapped: false });
    expect(additive.material).toMatchObject({ blending: AdditiveBlending, premultipliedAlpha: false, side: DoubleSide, forceSinglePass: true });
    expect(metaOf(normal.material).features.fog).toBe(false);
    expect(metaOf(additive.material).features).toMatchObject({ additive: true, fog: true, flipBackface: true });
    expect(metaOf(additive.material).fog).toBe(fog);
    expect(metaOf(additive.material).colorBoost.value).toBe(156.652);
    expect(metaOf(additive.material).opacityScale.value).toBe(0.7);
    expect(metaOf(additive.material).fresnel.value.toArray()).toEqual([0.1, 0.9, 1.1]);
    expect(metaOf(additive.material).fresnelExponent.value).toBe(2.5);
    expect(metaOf(additive.material).distanceFade.value.toArray()).toEqual([0.7, 0.3, 2]);
    expect(metaOf(additive.material).fadeDistance.value).toBe(210);
    compileWgsl(normal);
    compileWgsl(additive);
    renderer.dispose();
  });

  it('specializes away white masks and the identity distance and feather falloffs', () => {
    const white = { encoding: 'r8' as const, mips: [{ width: 4, height: 4, data: new Uint8Array(16).fill(255) }] };
    const source = layer();
    const renderer = new SkyEffectsRenderer({ layers: [layer({
      masks: [{ ...source.params.masks[0], texture: 'white' }, source.params.masks[1], { ...source.params.masks[2], texture: null }],
      fadeDistance: 0,
      fade: { min: 0, max: 1, falloff: 1 },
      depthFeather: { distance: 1, falloff: 1 },
    })] }, { texture: (path) => path === 'white' ? white : textureAsset() });
    const featheredMesh = renderer.featheredRoot.children[0] as Mesh<BufferGeometry, MeshBasicNodeMaterial>;
    expect(metaOf(featheredMesh.material).features).toMatchObject({
      depthFeather: true,
      featherFalloff: false,
      distanceFade: false,
      distanceFalloff: false,
      mask1: false,
      mask2: true,
      mask3: false,
      tintMask: false,
    });
    compileWgsl(featheredMesh);
    renderer.dispose();
  });

  it('only displays feathered geometry with an opaque depth capture and borrows that texture', () => {
    const renderer = new SkyEffectsRenderer({
      layers: [layer(), layer({ depthFeather: { distance: 20, falloff: 1.5 } })],
    }, { texture: textureAsset });
    const feathered = renderer.featheredRoot.children[0] as Mesh<BufferGeometry, MeshBasicNodeMaterial>;
    const depth = new DepthTexture(640, 480);
    const dispose = vi.spyOn(depth, 'dispose');
    expect(feathered.visible).toBe(false);
    expect(meshOf(renderer).visible).toBe(true);
    const viewport = new Vector4(0, 60, 640, 360);
    renderer.setOpaqueDepth({ texture: depth, viewport });
    expect(feathered.visible).toBe(true);
    expect(metaOf(feathered.material).features.depthFeather).toBe(true);
    expect(metaOf(feathered.material).opaqueSkyDepth.value).toBe(depth);
    expect(metaOf(feathered.material).skyViewport.value.toArray()).toEqual(viewport.toArray());
    const wgsl = compileWgsl(feathered);
    expect(wgsl.fragmentShader).toContain('textureLoad');
    renderer.setOpaqueDepth(null);
    expect(feathered.visible).toBe(false);
    renderer.dispose();
    expect(dispose).not.toHaveBeenCalled();
  });

  it('disposes each owned texture once, destroys the draws and detaches the root', () => {
    const renderer = new SkyEffectsRenderer({ layers: [layer(), layer()] }, { texture: textureAsset });
    const scene = new Group().add(renderer.root);
    const first = meshOf(renderer, 0);
    const second = meshOf(renderer, 1);
    const m0 = metaOf(first.material);
    const resources = [
      first.geometry, second.geometry, first.material, second.material,
      m0.colorTexture.value, m0.mask1.value, m0.mask2.value, m0.tintMask.value,
    ];
    const spies = resources.map((resource) => vi.spyOn(resource, 'dispose'));
    renderer.dispose();
    renderer.dispose();
    expect(scene.children).toEqual([]);
    expect(renderer.root.children).toEqual([]);
    for (const spy of spies) expect(spy).toHaveBeenCalledOnce();
  });
});
