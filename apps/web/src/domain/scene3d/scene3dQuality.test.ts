// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  aoStrengthForLevel,
  DEFAULT_SCENE3D_QUALITY,
  detectScene3DQualityPreset,
  fsrRenderScale,
  fsrUpscaleRatio,
  getScene3DQuality,
  msaaSamplesForMode,
  pomStrengthForLevel,
  resetScene3DQuality,
  SCENE3D_QUALITY_PRESETS,
  SCENE3D_QUALITY_STORAGE_KEY,
  setScene3DQuality,
  subscribeScene3DQuality,
} from './scene3dQuality';

beforeEach(() => {
  localStorage.clear();
  resetScene3DQuality();
});

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
  resetScene3DQuality();
});

describe('scene3dQuality presets and helpers', () => {
  it('defaults to the high preset with temporal FSR Ultra Quality enabled', () => {
    expect(DEFAULT_SCENE3D_QUALITY).toEqual(SCENE3D_QUALITY_PRESETS.high);
    expect(DEFAULT_SCENE3D_QUALITY).toEqual({
      upscalerMethod: 'temporal',
      fsr: 'ultra-quality',
      fsrSharpness: 0.2,
      msaa: '2x',
      dynamicShadows: 'all',
      ambientOcclusion: 'medium',
      parallaxOcclusion: 'high',
    });
    expect(Object.isFrozen(DEFAULT_SCENE3D_QUALITY)).toBe(true);
    expect(Object.isFrozen(SCENE3D_QUALITY_PRESETS)).toBe(true);
  });

  it('detects every built-in preset and custom combinations', () => {
    expect(detectScene3DQualityPreset(SCENE3D_QUALITY_PRESETS.ultra)).toBe('ultra');
    expect(detectScene3DQualityPreset(SCENE3D_QUALITY_PRESETS.high)).toBe('high');
    expect(detectScene3DQualityPreset(SCENE3D_QUALITY_PRESETS.balanced)).toBe('balanced');
    expect(detectScene3DQualityPreset(SCENE3D_QUALITY_PRESETS.performance)).toBe('performance');
    expect(
      detectScene3DQualityPreset({
        ...SCENE3D_QUALITY_PRESETS.high,
        msaa: '4x',
      }),
    ).toBe('custom');
    expect(
      detectScene3DQualityPreset({
        ...SCENE3D_QUALITY_PRESETS.high,
        upscalerMethod: 'spatial',
      }),
    ).toBe('custom');
  });

  it('maps FSR modes, MSAA modes, AO levels, and POM levels to renderer parameters', () => {
    expect(fsrUpscaleRatio('off')).toBe(1);
    expect(fsrUpscaleRatio('ultra-quality')).toBe(1.3);
    expect(fsrUpscaleRatio('quality')).toBe(1.5);
    expect(fsrUpscaleRatio('balanced')).toBe(1.7);
    expect(fsrUpscaleRatio('performance')).toBe(2);

    expect(fsrRenderScale('off')).toBe(1);
    expect(fsrRenderScale('ultra-quality')).toBeCloseTo(1 / 1.3, 6);
    expect(fsrRenderScale('quality')).toBeCloseTo(1 / 1.5, 6);
    expect(fsrRenderScale('balanced')).toBeCloseTo(1 / 1.7, 6);
    expect(fsrRenderScale('performance')).toBe(0.5);

    expect(msaaSamplesForMode('off')).toBe(0);
    expect(msaaSamplesForMode('2x')).toBe(2);
    expect(msaaSamplesForMode('4x')).toBe(4);

    expect(aoStrengthForLevel('off')).toBe(0);
    expect(aoStrengthForLevel('medium')).toBe(0.35);
    expect(aoStrengthForLevel('high')).toBe(0.55);

    expect(pomStrengthForLevel('off')).toBe(0);
    expect(pomStrengthForLevel('medium')).toBe(0.65);
    expect(pomStrengthForLevel('high')).toBe(1.0);
  });
});

describe('scene3dQuality persisted reactive store', () => {
  it('persists updates to localStorage and notifies subscribers once per real change', () => {
    const listener = vi.fn();
    const unsubscribe = subscribeScene3DQuality(listener);

    const updated = setScene3DQuality({ upscalerMethod: 'spatial', fsr: 'quality', msaa: 'off' });
    expect(updated).toEqual({
      ...DEFAULT_SCENE3D_QUALITY,
      upscalerMethod: 'spatial',
      fsr: 'quality',
      msaa: 'off',
    });
    expect(Object.isFrozen(updated)).toBe(true);
    expect(getScene3DQuality()).toBe(updated);
    expect(JSON.parse(localStorage.getItem(SCENE3D_QUALITY_STORAGE_KEY)!)).toEqual(updated);
    expect(listener).toHaveBeenCalledTimes(1);

    // Repeating the same values does not trigger redundant notifications.
    setScene3DQuality({ upscalerMethod: 'spatial', fsr: 'quality', msaa: 'off' });
    expect(listener).toHaveBeenCalledTimes(1);

    resetScene3DQuality();
    expect(getScene3DQuality()).toBe(DEFAULT_SCENE3D_QUALITY);
    expect(localStorage.getItem(SCENE3D_QUALITY_STORAGE_KEY)).toBeNull();
    expect(listener).toHaveBeenCalledTimes(2);

    unsubscribe();
    setScene3DQuality(SCENE3D_QUALITY_PRESETS.ultra);
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it('clamps fsrSharpness into [0, 1] and falls back cleanly on corrupt localStorage JSON', () => {
    setScene3DQuality({ fsrSharpness: 3.5 });
    expect(getScene3DQuality().fsrSharpness).toBe(1);
    setScene3DQuality({ fsrSharpness: -0.4 });
    expect(getScene3DQuality().fsrSharpness).toBe(0);

    localStorage.setItem(SCENE3D_QUALITY_STORAGE_KEY, '{not valid json');
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);

    localStorage.setItem(
      SCENE3D_QUALITY_STORAGE_KEY,
      JSON.stringify({
        upscalerMethod: 'temporal',
        fsr: 'invalid-mode',
        fsrSharpness: 0.2,
        msaa: '2x',
        dynamicShadows: 'all',
        ambientOcclusion: 'medium',
        parallaxOcclusion: 'high',
      }),
    );
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);

    localStorage.setItem(
      SCENE3D_QUALITY_STORAGE_KEY,
      JSON.stringify({
        upscalerMethod: 'invalid-method',
        fsr: 'quality',
        fsrSharpness: 0.2,
        msaa: '2x',
        dynamicShadows: 'all',
        ambientOcclusion: 'medium',
        parallaxOcclusion: 'high',
      }),
    );
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);

    localStorage.setItem(
      SCENE3D_QUALITY_STORAGE_KEY,
      JSON.stringify({
        upscalerMethod: 'temporal',
        fsr: 'off',
        fsrSharpness: 5,
        msaa: '4x',
        dynamicShadows: 'all',
        ambientOcclusion: 'high',
        parallaxOcclusion: 'high',
      }),
    );
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);

    localStorage.setItem(
      SCENE3D_QUALITY_STORAGE_KEY,
      JSON.stringify(SCENE3D_QUALITY_PRESETS.performance),
    );
    expect(getScene3DQuality()).toBe(SCENE3D_QUALITY_PRESETS.performance);
  });

  it('supports functional updates and cross-tab storage events', () => {
    const listener = vi.fn();
    const unsubscribe = subscribeScene3DQuality(listener);

    setScene3DQuality((current) => ({ ...current, dynamicShadows: 'sun' }));
    expect(getScene3DQuality().dynamicShadows).toBe('sun');
    expect(listener).toHaveBeenCalledTimes(1);

    const payload = JSON.stringify(SCENE3D_QUALITY_PRESETS.ultra);
    localStorage.setItem(SCENE3D_QUALITY_STORAGE_KEY, payload);
    window.dispatchEvent(
      new StorageEvent('storage', {
        key: SCENE3D_QUALITY_STORAGE_KEY,
        newValue: payload,
      }),
    );
    expect(getScene3DQuality()).toBe(SCENE3D_QUALITY_PRESETS.ultra);
    expect(listener).toHaveBeenCalledTimes(2);

    unsubscribe();
  });
});
