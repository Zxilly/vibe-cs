import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  detectScene3DQualityPreset,
  getScene3DQuality,
  resetScene3DQuality,
  setScene3DQuality,
  subscribeScene3DQuality,
  toNativeRenderQuality,
} from './scene3dQuality';

beforeEach(() => {
  globalThis.localStorage?.clear();
  resetScene3DQuality();
});

afterEach(() => {
  globalThis.localStorage?.clear();
  resetScene3DQuality();
});

describe('scene3dQuality', () => {
  it('defaults to the high native preset and detects custom overrides across all 7 controls', () => {
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);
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
    });

    setScene3DQuality({ msaaSamples: 2, aoLevel: 'off', bloomEnabled: false });
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('custom');
    expect(getScene3DQuality()).toMatchObject({
      resolutionScale: 1.25,
      msaaSamples: 2,
      aoLevel: 'off',
      bloomEnabled: false,
    });
  });

  it('clamps out-of-range numeric values safely', () => {
    setScene3DQuality({ resolutionScale: 5.0, exposureBias: 0.1, fsrSharpness: 2.5 });
    expect(getScene3DQuality()).toMatchObject({
      resolutionScale: 1.5,
      exposureBias: 0.5,
      fsrSharpness: 1.0,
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
