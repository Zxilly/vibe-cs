import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  SCENE3D_QUALITY_STORAGE_KEY,
  detectScene3DQualityPreset,
  fsrRenderScale,
  fsrUpscaleRatio,
  getScene3DQuality,
  isFsr3TemporalActive,
  isScene3DFsrMode,
  isScene3DUpscalerMethod,
  resetScene3DQuality,
  setScene3DQuality,
  subscribeScene3DQuality,
  toNativeRenderQuality,
  type Scene3DFsrMode,
  type Scene3DUpscalerMethod,
} from './scene3dQuality';

function installMemoryLocalStorage(): Map<string, string> {
  const store = new Map<string, string>();
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => {
      store.set(key, value);
    },
    removeItem: (key: string) => {
      store.delete(key);
    },
    clear: () => {
      store.clear();
    },
  });
  return store;
}

beforeEach(() => {
  globalThis.localStorage?.clear();
  resetScene3DQuality();
});

afterEach(() => {
  globalThis.localStorage?.clear();
  resetScene3DQuality();
  vi.unstubAllGlobals();
});

describe('scene3dQuality', () => {
  it('defaults to the high native preset and detects custom overrides across controls', () => {
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);
    expect(toNativeRenderQuality(DEFAULT_SCENE3D_QUALITY)).toMatchObject({
      resolutionScale: 1,
      fsrMode: 'off',
      msaaSamples: 4,
    });
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('high');

    setScene3DQuality(SCENE3D_QUALITY_PRESETS.ultra);
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('ultra');
    expect(toNativeRenderQuality(getScene3DQuality())).toEqual({
      resolutionScale: 1.25,
      exposureBias: 1.0,
      msaaSamples: 4,
      aoLevel: 'high',
      shadowMode: 'all',
      pomLevel: 'high',
      bloomEnabled: true,
      fsrSharpness: 0.2,
      fsrMode: 'off',
      upscalerMethod: 'temporal',
    });

    setScene3DQuality({ msaaSamples: 2, aoLevel: 'off', bloomEnabled: false });
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('custom');
    expect(getScene3DQuality()).toMatchObject({
      resolutionScale: 1.25,
      fsr: 'off',
      upscalerMethod: 'temporal',
      msaaSamples: 2,
      aoLevel: 'off',
      bloomEnabled: false,
    });
  });

  it('maps FSR/DLSS modes, upscaler methods, and auto-disables MSAA for temporal upscalers', () => {
    expect(fsrUpscaleRatio('off')).toBe(1.0);
    expect(fsrUpscaleRatio('native-aa')).toBe(1.0);
    expect(fsrUpscaleRatio('ultra-quality')).toBe(1.3);
    expect(fsrUpscaleRatio('quality')).toBe(1.5);
    expect(fsrUpscaleRatio('balanced')).toBe(1.7);
    expect(fsrUpscaleRatio('performance')).toBe(2.0);
    expect(fsrRenderScale('native-aa')).toBe(1.0);
    expect(fsrRenderScale('performance')).toBe(0.5);

    expect(isScene3DFsrMode('native-aa')).toBe(true);
    expect(isScene3DFsrMode('ultra-quality')).toBe(true);
    expect(isScene3DFsrMode('invalid')).toBe(false);
    expect(isScene3DUpscalerMethod('dlss')).toBe(true);
    expect(isScene3DUpscalerMethod('temporal')).toBe(true);
    expect(isScene3DUpscalerMethod('spatial')).toBe(true);
    expect(isScene3DUpscalerMethod('xess')).toBe(false);

    setScene3DQuality(SCENE3D_QUALITY_PRESETS.balanced);
    expect(isFsr3TemporalActive(getScene3DQuality())).toBe(true);
    expect(toNativeRenderQuality(getScene3DQuality())).toEqual({
      resolutionScale: 1.0,
      exposureBias: 1.0,
      msaaSamples: 1,
      aoLevel: 'medium',
      shadowMode: 'sun',
      pomLevel: 'medium',
      bloomEnabled: true,
      fsrSharpness: 0.25,
      fsrMode: 'quality',
      upscalerMethod: 'dlss',
    });

    setScene3DQuality({ fsr: 'native-aa', upscalerMethod: 'dlss' });
    expect(isFsr3TemporalActive(getScene3DQuality())).toBe(true);
    expect(toNativeRenderQuality(getScene3DQuality())).toMatchObject({
      fsrMode: 'native-aa',
      upscalerMethod: 'dlss',
      msaaSamples: 1,
    });

    setScene3DQuality({ fsr: 'quality', upscalerMethod: 'spatial', msaaSamples: 2 });
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('custom');
    expect(isFsr3TemporalActive(getScene3DQuality())).toBe(false);
    expect(toNativeRenderQuality(getScene3DQuality())).toMatchObject({
      fsrMode: 'quality',
      upscalerMethod: 'spatial',
      msaaSamples: 2,
    });
  });

  it('clamps out-of-range numeric values and sanitizes invalid persisted FSR fields', () => {
    installMemoryLocalStorage();
    resetScene3DQuality();

    setScene3DQuality({
      resolutionScale: 5.0,
      exposureBias: 0.1,
      fsrSharpness: 2.5,
      fsr: 'bogus-mode' as Scene3DFsrMode,
      upscalerMethod: 'bogus-method' as Scene3DUpscalerMethod,
    });
    expect(getScene3DQuality()).toMatchObject({
      resolutionScale: 1.5,
      exposureBias: 0.5,
      fsrSharpness: 1.0,
      fsr: DEFAULT_SCENE3D_QUALITY.fsr,
      upscalerMethod: DEFAULT_SCENE3D_QUALITY.upscalerMethod,
    });

    globalThis.localStorage.setItem(
      SCENE3D_QUALITY_STORAGE_KEY,
      JSON.stringify({
        resolutionScale: 0.9,
        fsr: 'bogus-mode',
        upscalerMethod: 'bogus-method',
        msaaSamples: 2,
      }),
    );
    expect(getScene3DQuality()).toMatchObject({
      resolutionScale: 0.9,
      fsr: DEFAULT_SCENE3D_QUALITY.fsr,
      upscalerMethod: DEFAULT_SCENE3D_QUALITY.upscalerMethod,
      msaaSamples: 2,
    });

    globalThis.localStorage.setItem(
      SCENE3D_QUALITY_STORAGE_KEY,
      JSON.stringify({
        fsr: 'ultra-quality',
        upscalerMethod: 'spatial',
      }),
    );
    expect(getScene3DQuality()).toMatchObject({
      fsr: 'ultra-quality',
      upscalerMethod: 'spatial',
    });
  });

  it('notifies subscribers on updates and ignores no-op writes', () => {
    const listener = vi.fn();
    const unsub = subscribeScene3DQuality(listener);
    try {
      setScene3DQuality(SCENE3D_QUALITY_PRESETS.performance);
      expect(listener).toHaveBeenCalledTimes(1);
      setScene3DQuality(SCENE3D_QUALITY_PRESETS.performance);
      expect(listener).toHaveBeenCalledTimes(1);
      expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.performance);
    } finally {
      unsub();
    }
  });
});
