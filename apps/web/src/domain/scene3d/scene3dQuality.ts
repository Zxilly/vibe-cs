import { useSyncExternalStore } from 'react';

import type { NativeRenderQuality } from './nativeScene3d';

export const SCENE3D_QUALITY_PRESET_NAMES = ['ultra', 'high', 'balanced', 'performance'] as const;
export type Scene3DQualityPreset = (typeof SCENE3D_QUALITY_PRESET_NAMES)[number];
export type Scene3DQualityPresetSelection = Scene3DQualityPreset | 'custom';

export interface Scene3DQualitySettings {
  readonly resolutionScale: number;
  readonly exposureBias: number;
}

export const SCENE3D_QUALITY_STORAGE_KEY = 'vibe-cs:scene3d-quality';

const PRESET_SET: ReadonlySet<string> = new Set(SCENE3D_QUALITY_PRESET_NAMES);

export function isScene3DQualityPreset(value: unknown): value is Scene3DQualityPreset {
  return typeof value === 'string' && PRESET_SET.has(value);
}

export const SCENE3D_QUALITY_PRESETS: Readonly<Record<Scene3DQualityPreset, Scene3DQualitySettings>> =
  Object.freeze({
    ultra: Object.freeze({ resolutionScale: 1.25, exposureBias: 1.0 }),
    high: Object.freeze({ resolutionScale: 1.0, exposureBias: 1.0 }),
    balanced: Object.freeze({ resolutionScale: 0.85, exposureBias: 1.0 }),
    performance: Object.freeze({ resolutionScale: 0.67, exposureBias: 1.0 }),
  });

export const DEFAULT_SCENE3D_QUALITY: Scene3DQualitySettings = SCENE3D_QUALITY_PRESETS.high;

function sanitizeSettings(raw: unknown): Scene3DQualitySettings {
  if (typeof raw !== 'object' || raw === null) return DEFAULT_SCENE3D_QUALITY;
  const candidate = raw as Partial<Scene3DQualitySettings>;
  const resolutionScale = typeof candidate.resolutionScale === 'number' && Number.isFinite(candidate.resolutionScale)
    ? Math.min(1.5, Math.max(0.5, Math.round(candidate.resolutionScale * 100) / 100))
    : DEFAULT_SCENE3D_QUALITY.resolutionScale;
  const exposureBias = typeof candidate.exposureBias === 'number' && Number.isFinite(candidate.exposureBias)
    ? Math.min(2.0, Math.max(0.5, Math.round(candidate.exposureBias * 100) / 100))
    : DEFAULT_SCENE3D_QUALITY.exposureBias;
  return Object.freeze({ resolutionScale, exposureBias });
}

function readStoredSettings(): Scene3DQualitySettings {
  if (typeof localStorage === 'undefined') return DEFAULT_SCENE3D_QUALITY;
  try {
    const raw = localStorage.getItem(SCENE3D_QUALITY_STORAGE_KEY);
    if (raw === null) return DEFAULT_SCENE3D_QUALITY;
    return sanitizeSettings(JSON.parse(raw));
  } catch {
    return DEFAULT_SCENE3D_QUALITY;
  }
}

let currentSettings: Scene3DQualitySettings = readStoredSettings();
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) listener();
}

export function getScene3DQuality(): Scene3DQualitySettings {
  return currentSettings;
}

export function setScene3DQuality(next: Scene3DQualitySettings): void {
  const sanitized = sanitizeSettings(next);
  if (
    sanitized.resolutionScale === currentSettings.resolutionScale
    && sanitized.exposureBias === currentSettings.exposureBias
  ) {
    return;
  }
  currentSettings = sanitized;
  if (typeof localStorage !== 'undefined') {
    try {
      localStorage.setItem(SCENE3D_QUALITY_STORAGE_KEY, JSON.stringify(sanitized));
    } catch {
      // Ignore storage quota errors.
    }
  }
  notify();
}

export function resetScene3DQuality(): void {
  setScene3DQuality(DEFAULT_SCENE3D_QUALITY);
}

export function detectScene3DQualityPreset(settings: Scene3DQualitySettings): Scene3DQualityPresetSelection {
  for (const name of SCENE3D_QUALITY_PRESET_NAMES) {
    const preset = SCENE3D_QUALITY_PRESETS[name];
    if (
      Math.abs(preset.resolutionScale - settings.resolutionScale) < 1e-4
      && Math.abs(preset.exposureBias - settings.exposureBias) < 1e-4
    ) {
      return name;
    }
  }
  return 'custom';
}

export function toNativeRenderQuality(settings: Scene3DQualitySettings): NativeRenderQuality {
  return {
    resolutionScale: settings.resolutionScale,
    exposureBias: settings.exposureBias,
  };
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useScene3DQuality(): Scene3DQualitySettings {
  return useSyncExternalStore(subscribe, getScene3DQuality, () => DEFAULT_SCENE3D_QUALITY);
}
