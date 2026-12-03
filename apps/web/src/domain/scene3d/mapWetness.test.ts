import { Texture } from 'three';
import { describe, expect, it, vi } from 'vitest';

import type { MapLayer, MapTexture, MapWetness } from '../../data/mapSceneBinary';
import { bindBorderRoughness, bindWetness, heightArrayLayers } from './mapWetness';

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

describe('environment wetness bindings', () => {
  it('leaves materials and textures alone when wetness or weather coverage is absent', () => {
    const texture = vi.fn(() => new Texture());
    const defines = {};
    expect(bindWetness(null, weather, texture, defines, {})).toEqual({});
    expect(bindWetness(wetness, { ...weather, coverage: 0 }, texture, defines, {})).toEqual({});
    expect(defines).toEqual({});
    expect(texture).not.toHaveBeenCalled();
  });

  it('uses the layers already sampled by a terrain blend and binds the authored weather', () => {
    const waves = new Texture();
    const texture = vi.fn(() => waves);
    const defines = {};
    const uniforms = bindWetness(wetness, weather, texture, defines, {});
    expect(defines).toEqual({ MAP_WETNESS: '', MAP_PAINT: '' });
    expect(texture.mock.calls).toEqual([[0, false]]);
    expect(uniforms['wetWaves']!.value).toBe(waves);
    expect(uniforms['wetWeather']!.value.toArray()).toEqual([1, 0, 0.1, 1]);
    expect(uniforms['wetWindDirection']!.value).toBe(0.25);
  });

  it('reuses a single layer height texture already bound for occlusion', () => {
    const waves = new Texture();
    const height = new Texture();
    const defines = {};
    const uniforms = bindWetness({
      ...wetness, height: { texture: 1, uv: layer.uv, uvSet: 0, scale: 0.8, zero: 0.4 },
    }, null, (index) => index === 0 ? waves : height, defines, { occlusionMap0: { value: height } });
    expect(defines).toMatchObject({ MAP_WET_HEIGHT: 0, MAP_WET_HEIGHT_SHARED: 'occlusionMap0', MAP_SURFACE_PROJECTED: '' });
    expect(uniforms).not.toHaveProperty('wetHeightMap');
    expect(uniforms['wetHeightBand']!.value).toEqual([0.8, 0.4]);
  });

  it('binds the compiled VFX sediment height in the authored height band', () => {
    const uniforms = bindWetness({ ...wetness, sedimentHeight: 0.875 }, weather, () => new Texture(), {}, {});
    expect(uniforms['wetHeightShape']!.value.toArray()).toEqual([32, 1, 0.75, 0]);
  });

  it('packs only matching BC7 mip chains without grouping a mismatched height map', () => {
    const texture = (width: number, encoding: MapTexture['encoding'] = 'bc7'): MapTexture =>
      ({ encoding, mips: [{ width, height: width, data: new Uint8Array(16) }] });
    const layers = [layer, { ...layer, height: 1 }, { ...layer, height: 2 }];
    expect(heightArrayLayers(layers, [texture(4), texture(8), texture(4)])).toEqual([0, 2]);
    expect(heightArrayLayers(layers, [texture(4), texture(8), texture(4, 'rgba8')])).toEqual([]);
  });

  it('can bind border roughness independently of weather', () => {
    const defines = {};
    const uniforms = bindBorderRoughness([layer, {
      ...layer, borderRoughness: { roughness: 0, spread: 0.25, softness: 0.5, offset: 0, layerAmount: [1, 0.5], tintMask: true },
    }], defines);
    expect(defines).toEqual({ MAP_BORDER_ROUGHNESS: '' });
    expect([...uniforms['borderShape']!.value]).toEqual([0, 0.25, 0.5, 0, 0, 0, 0, 0]);
    expect([...uniforms['borderLayer']!.value]).toEqual([1, 0.5, 1, 1, 0, 0, 0, 0]);
  });
});
