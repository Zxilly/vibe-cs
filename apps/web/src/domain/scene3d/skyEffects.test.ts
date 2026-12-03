import {
  AdditiveBlending, ClampToEdgeWrapping, DepthTexture, DoubleSide, FrontSide, GLSL3, Group, MirroredRepeatWrapping,
  NoColorSpace, NormalBlending, SRGBColorSpace, Vector3, Vector4, type BufferGeometry, type Mesh, type ShaderMaterial,
} from 'three';
import { describe, expect, it, vi } from 'vitest';

import type { AssetTexture } from '../../data/assetContainer';
import { mapFogWorldToCube } from './mapAtmosphereShader';
import { SkyEffectsRenderer, type SkyEffectLayer } from './skyEffects';

it('maps Three Y to the cubemap vertical axis and combines entity yaw with material turns', () => {
  const rotation = mapFogWorldToCube(180, 0.25);
  expect(new Vector3(0, 1, 0).applyMatrix3(rotation).toArray()).toEqual([0, 0, 1]);
  const forward = new Vector3(1, 0, 0).applyMatrix3(rotation);
  expect(forward.x).toBeCloseTo(0);
  expect(forward.y).toBeCloseTo(-1);
  expect(forward.z).toBe(0);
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

function texture(): AssetTexture {
  return { encoding: 'rgba8', mips: [{ width: 1, height: 1, data: new Uint8Array([255, 255, 255, 255]) }] };
}

function mesh(renderer: SkyEffectsRenderer, index = 0): Mesh<BufferGeometry, ShaderMaterial> {
  return renderer.root.children[index] as Mesh<BufferGeometry, ShaderMaterial>;
}

describe('SkyEffectsRenderer', () => {
  it('places the prefab geometry in the sky camera basis and keeps Source UVs and winding', () => {
    const renderer = new SkyEffectsRenderer({ layers: [layer()] }, { texture });
    const { geometry, material, name, renderOrder } = mesh(renderer);
    expect(name).toBe('clouds.vmat');
    expect(renderOrder).toBe(4);
    expect(Array.from(geometry.attributes.position!.array)).toEqual([1, 3, -2, 4, 6, -5, 7, 10, -8]);
    expect(Array.from(geometry.attributes.normal!.array)).toEqual([0, 0, -1, 0, 0, -1, 0, 0, -1]);
    expect(Array.from(geometry.attributes.uv!.array)).toEqual([0, 0, 1, 0, 1, 1]);
    expect(Array.from(geometry.index!.array)).toEqual([0, 1, 2]);
    expect(geometry.attributes.effectTint!.normalized).toBe(true);
    expect(Array.from(geometry.attributes.effectTint!.array).slice(0, 4)).toEqual([255, 127, 63, 31]);
    expect(material.glslVersion).toBe(GLSL3);
    expect(material.side).toBe(FrontSide);
    renderer.dispose();
  });

  it('uses one absolute clock, three independent UV transforms and linear masks', () => {
    const load = vi.fn(texture);
    const renderer = new SkyEffectsRenderer({ layers: [layer(), layer()] }, { texture: load });
    const u = mesh(renderer).material.uniforms;
    expect(load.mock.calls).toEqual([['glow.vtex', 'color'], ['shape.vtex', 'mask'], ['noise.vtex', 'mask']]);
    expect(u.colorTexture!.value).toMatchObject({ colorSpace: SRGBColorSpace, wrapS: ClampToEdgeWrapping, wrapT: MirroredRepeatWrapping });
    expect(u.mask1!.value.colorSpace).toBe(NoColorSpace);
    expect(u.mask2!.value).toBe(u.mask3!.value);
    expect(u.mask2!.value).toBe(mesh(renderer, 1).material.uniforms.mask2!.value);
    expect(u.effectSeconds).toBe(mesh(renderer, 1).material.uniforms.effectSeconds);
    expect(u.maskScale!.value).toEqual(new Float32Array([5, 6, 1, 1.5, 5, 5]));
    expect(u.maskPan!.value).toEqual(new Float32Array([-0.002, 0.004, 0, 0.001, -0.01, 0.01]));
    expect(u.colorScroll!.value).toEqual([0.02, -0.01]);
    expect(u.colorTint!.value.r).toBeCloseTo(0.214, 3);
    expect(u.tintMask!.value.image.data).toEqual(new Uint8Array([255, 255, 255, 255]));
    for (const time of [24.125, 24.125, -1, 7, 24.125]) {
      renderer.update(time);
      expect(u.effectSeconds!.value).toBe(time);
    }
    renderer.dispose();
  });

  it('selects alpha or additive HDR blending, and uses the authored fades and fog inputs', () => {
    const fog = { mapFogWorldScale: { value: 16 } };
    const renderer = new SkyEffectsRenderer({
      layers: [layer(), layer({ blend: 'additive', colorBoost: 156.652, fogEnabled: true, twoSided: true, flipBackfaceNormals: true })],
    }, { texture, fog });
    const normal = mesh(renderer).material;
    const additive = mesh(renderer, 1).material;
    expect(normal).toMatchObject({ blending: NormalBlending, transparent: true, depthTest: true, depthWrite: false, toneMapped: false });
    expect(additive).toMatchObject({ blending: AdditiveBlending, premultipliedAlpha: false, side: DoubleSide, forceSinglePass: true });
    expect(normal.defines.EFFECT_FOG).toBeUndefined();
    expect(additive.defines).toMatchObject({ EFFECT_ADDITIVE: 1, EFFECT_FOG: 1, EFFECT_FLIP_BACKFACE: 1 });
    expect(additive.uniforms.mapFogWorldScale).toBe(fog.mapFogWorldScale);
    expect(additive.uniforms.colorBoost!.value).toBe(156.652);
    expect(additive.uniforms.opacityScale!.value).toBe(0.7);
    expect(additive.uniforms.fresnel!.value).toEqual([0.1, 0.9, 1.1]);
    expect(additive.uniforms.fresnelExponent!.value).toBe(2.5);
    expect(additive.uniforms.distanceFade!.value).toEqual([0.7, 0.3, 2]);
    expect(additive.uniforms.fadeDistance!.value).toBe(210);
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
    })] }, { texture: (path) => path === 'white' ? white : texture() });
    const shader = (renderer.featheredRoot.children[0] as Mesh<BufferGeometry, ShaderMaterial>).material;
    expect(shader.defines).toEqual({ EFFECT_DEPTH_FEATHER: 1, EFFECT_MASK2: 1 });
    renderer.dispose();
  });

  it('only displays feathered geometry with an opaque depth capture and borrows that texture', () => {
    const renderer = new SkyEffectsRenderer({
      layers: [layer(), layer({ depthFeather: { distance: 20, falloff: 1.5 } })],
    }, { texture });
    const feathered = renderer.featheredRoot.children[0] as Mesh<BufferGeometry, ShaderMaterial>;
    const depth = new DepthTexture(640, 480);
    const dispose = vi.spyOn(depth, 'dispose');
    expect(feathered.visible).toBe(false);
    expect(mesh(renderer).visible).toBe(true);
    const viewport = new Vector4(0, 60, 640, 360);
    renderer.setOpaqueDepth({ texture: depth, viewport });
    expect(feathered.visible).toBe(true);
    expect(feathered.material.defines.EFFECT_DEPTH_FEATHER).toBe(1);
    expect(feathered.material.uniforms.opaqueSkyDepth!.value).toBe(depth);
    expect(feathered.material.uniforms.skyViewport!.value.toArray()).toEqual(viewport.toArray());
    renderer.setOpaqueDepth(null);
    expect(feathered.visible).toBe(false);
    renderer.dispose();
    expect(dispose).not.toHaveBeenCalled();
  });

  it('disposes each owned texture once, destroys the draws and detaches the root', () => {
    const renderer = new SkyEffectsRenderer({ layers: [layer(), layer()] }, { texture });
    const scene = new Group().add(renderer.root);
    const first = mesh(renderer);
    const second = mesh(renderer, 1);
    const resources = [
      first.geometry, second.geometry, first.material, second.material,
      ...['colorTexture', 'mask1', 'mask2', 'tintMask'].map((key) => first.material.uniforms[key]!.value),
    ];
    const spies = resources.map((resource) => vi.spyOn(resource, 'dispose'));
    renderer.dispose();
    renderer.dispose();
    expect(scene.children).toEqual([]);
    expect(renderer.root.children).toEqual([]);
    for (const spy of spies) expect(spy).toHaveBeenCalledOnce();
  });
});
