import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  detectScene3DQualityPreset,
  getScene3DQuality,
  resetScene3DQuality,
  setScene3DQuality,
  toNativeRenderQuality,
} from './scene3dQuality';

beforeEach(() => {
  resetScene3DQuality();
});

afterEach(() => {
  resetScene3DQuality();
});

describe('scene3dQuality', () => {
  it('defaults to the high native preset and detects custom overrides', () => {
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('high');

    setScene3DQuality(SCENE3D_QUALITY_PRESETS.ultra);
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('ultra');
    expect(toNativeRenderQuality(getScene3DQuality())).toEqual({
      resolutionScale: 1.25,
      exposureBias: 1.0,
    });

    setScene3DQuality({ resolutionScale: 0.9, exposureBias: 1.2 });
    expect(detectScene3DQualityPreset(getScene3DQuality())).toBe('custom');
  });

  it('clamps out-of-range values safely', () => {
    setScene3DQuality({ resolutionScale: 5.0, exposureBias: 0.1 });
    expect(getScene3DQuality()).toEqual({ resolutionScale: 1.5, exposureBias: 0.5 });
  });
});
