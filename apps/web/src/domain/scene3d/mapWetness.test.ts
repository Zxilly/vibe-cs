import { BoxGeometry, DataTexture, Mesh, PerspectiveCamera, Texture } from 'three';
import { Fn, float, normalWorld, positionWorld, texture, vec2, vec3, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import type { MapLayer, MapTexture, MapWetness } from '../../data/mapSceneBinary';
import {
  bindBorderRoughness, bindWetness, heightArrayLayers, tslApplyMapWetness, tslBorderRoughness,
  tslNewBorder, tslOldBorder, tslPuddleDiffuse,
} from './mapWetness';

const wetness: MapWetness = {
  waves: 0, height: null, darkening: [1, 1, 1], sedimentTint: [0.15, 0.07, 0.03],
  sedimentOpacity: 0.5, sedimentHeight: 1, puddleHeight: 0.5, puddleStrength: 1,
  puddleSoftness: 0.16, puddleRoughness: 0.01, edgeStrength: 0.5, edgeSpread: 0.2,
  edgeSoftness: 0.2, sheenStrength: 1, horizontalTolerance: 32, underlyingHeightInfluence: 1,
  rainStrength: 1, rippleStrength: 1, verticalPuddles: false, adjustHeight: false,
};
const weather = { coverage: 1, drying: 0, rain: 0.1, ripples: 1, direction: 0.25 };

const layer: MapLayer = {
  texture: 0, height: 0, uvSet: 1, uv: [1, 0, 0, 0, 1, 0], correct: null,
  tinted: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0], tintMask: [1, 1], modelTint: false,
  vertexColorMode: 0, heightScale: 1, heightZero: 0.5, softness: 0.01, maskWithHeight: 0,
  underlying: 1, colorOverlay: 0, colorReplace: 1, facing: null,
};

function compileWgsl(material: MeshBasicNodeMaterial): string {
  const mesh = new Mesh(new BoxGeometry(1, 1, 1), material);
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  (renderer as unknown as { hasFeature: () => boolean; backend: { renderer: unknown } }).hasFeature = () => true;
  (renderer as unknown as { backend: { renderer: unknown } }).backend.renderer = renderer;
  const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  mesh.geometry.dispose();
  return builder.fragmentShader;
}

describe('environment wetness bindings and TSL', () => {
  it('leaves materials and textures alone when wetness or weather coverage is absent', () => {
    const loadTex = vi.fn(() => new Texture());
    expect(bindWetness(null, weather, loadTex)).toBeNull();
    expect(bindWetness(wetness, { ...weather, coverage: 0 }, loadTex)).toBeNull();
    expect(loadTex).not.toHaveBeenCalled();
  });

  it('uses the layers already sampled by a terrain blend and binds the authored weather', () => {
    const waves = new DataTexture(new Uint8Array([128, 128, 0, 255]), 1, 1);
    const loadTex = vi.fn(() => waves);
    const bound = bindWetness(wetness, weather, loadTex)!;
    expect(loadTex.mock.calls).toEqual([[0, false]]);
    expect(bound.wetWavesTexture).toBe(waves);
    expect(bound.wetWeather.value.toArray()).toEqual([1, 0, 0.1, 1]);
    expect(bound.wetWindDirection.value).toBe(0.25);
    waves.dispose();
  });

  it('reuses a single layer height texture already bound for occlusion', () => {
    const waves = new Texture();
    const height = new Texture();
    const heightNode = texture(height);
    const bound = bindWetness({
      ...wetness, height: { texture: 1, uv: layer.uv, uvSet: 0, scale: 0.8, zero: 0.4 },
    }, null, (index) => index === 0 ? waves : height, new Map([[height, heightNode]]))!;
    expect(bound.height?.uvSet).toBe(0);
    expect(bound.height?.sharedFromSurface).toBe(true);
    expect(bound.height?.textureNode).toBe(heightNode);
    expect(bound.needsProjected).toBe(true);
    expect(bound.height?.band.value.toArray()).toEqual([0.8, 0.4]);
    waves.dispose();
    height.dispose();
  });

  it('binds the compiled VFX sediment height in the authored height band', () => {
    const tex = new Texture();
    const bound = bindWetness({ ...wetness, sedimentHeight: 0.875 }, weather, () => tex)!;
    expect(bound.wetHeightShape.value.toArray()).toEqual([32, 1, 0.75, 0]);
    tex.dispose();
  });

  it('packs only matching BC7 mip chains without grouping a mismatched height map', () => {
    const makeTex = (width: number, encoding: MapTexture['encoding'] = 'bc7'): MapTexture =>
      ({ encoding, mips: [{ width, height: width, data: new Uint8Array(16) }] });
    const layers = [layer, { ...layer, height: 1 }, { ...layer, height: 2 }];
    expect(heightArrayLayers(layers, [makeTex(4), makeTex(8), makeTex(4)])).toEqual([0, 2]);
    expect(heightArrayLayers(layers, [makeTex(4), makeTex(8), makeTex(4, 'rgba8')])).toEqual([]);
  });

  it('can bind border roughness independently of weather and compiles wetness + borders to WGSL', () => {
    const borders = bindBorderRoughness([layer, {
      ...layer, borderRoughness: { roughness: 0, spread: 0.25, softness: 0.5, offset: 0, layerAmount: [1, 0.5], tintMask: true },
    }])!;
    expect(borders.shapeValues).toEqual([[0, 0.25, 0.5, 0], [0, 0, 0, 0]]);
    expect(borders.layerValues).toEqual([[1, 0.5, 1, 1], [0, 0, 0, 0]]);

    const waves = new DataTexture(new Uint8Array([128, 128, 64, 200]), 1, 1);
    const bound = bindWetness(wetness, weather, () => waves)!;

    for (const newBlending of [false, true]) {
      const material = new MeshBasicNodeMaterial();
      material.fragmentNode = Fn(() => {
        const wetRes = tslApplyMapWetness({
          wetness: bound,
          newBlending,
          faceNormal: normalWorld,
          sourcePosition: positionWorld,
          paint: vec4(0.5, 0.2, 0.8, 0.4),
          wetHeight: float(0.45),
          wetDarkeningStrength: float(1.0),
          materialTime: float(1.5),
          albedo: vec3(0.5),
          normal: normalWorld,
          roughness: float(0.6),
          ao: float(0.9),
          reflectance: float(0.04),
          sampleWaves: (u) => bound.wetWaves!.sample(u),
        });
        const diff = tslPuddleDiffuse(wetRes.ambientNormal, wetRes.normal, vec3(0, 1, 0), wetRes.scattering);
        const b2 = newBlending
          ? tslNewBorder(borders.borderShape0, borders.borderLayer0, float(0.5), float(0.1), float(1.0), float(0.1), float(0.5), float(1.0), float(1.0))
          : tslOldBorder(borders.borderShape0, borders.borderLayer0, float(0.5), vec3(0.1, 1.0, 0.0), vec3(0.2, 1.0, 0.0), float(0.1), float(1.0), float(1.0));
        const rough = tslBorderRoughness(vec3(0.5, 0.6, 0.7), vec3(0.5, 0.5, 0.0), borders.borderShape0, borders.borderShape1, b2, vec2(0.0));
        return vec4(wetRes.albedo.mul(diff).add(rough), 1.0);
      })();
      const wgsl = compileWgsl(material);
      expect(wgsl).toContain('fwidth');
      material.dispose();
    }
    waves.dispose();
  });
});
