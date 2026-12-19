import { useEffect, useState } from 'react';
import { create } from 'zustand';
import { persist, type PersistStorage, type StorageValue } from 'zustand/middleware';

import {
  getNativeScene3DApi,
  type NativeFsrMode,
  type NativeMsaaSamples,
  type NativeQualityLevel,
  type NativeRenderQuality,
  type NativeShadowMode,
  type NativeUpscalerMethod,
} from './nativeScene3d';

export const SCENE3D_QUALITY_PRESET_NAMES = ['ultra', 'high', 'balanced', 'performance'] as const;
export const SCENE3D_FSR_MODES = [
  'off',
  'native-aa',
  'ultra-quality',
  'quality',
  'balanced',
  'performance',
] as const;
export const SCENE3D_UPSCALER_METHODS = ['dlss', 'temporal', 'spatial'] as const;
export const SCENE3D_QUALITY_LEVELS = ['off', 'medium', 'high'] as const;
export const SCENE3D_SHADOW_MODES = ['sun', 'all'] as const;

export type Scene3DQualityPreset = (typeof SCENE3D_QUALITY_PRESET_NAMES)[number];
export type Scene3DQualityPresetSelection = Scene3DQualityPreset | 'custom';
export type Scene3DFsrMode = NativeFsrMode;
export type Scene3DUpscalerMethod = NativeUpscalerMethod;
export type Scene3DMsaaSamples = NativeMsaaSamples;
export type Scene3DQualityLevel = NativeQualityLevel;
export type Scene3DShadowMode = NativeShadowMode;

export interface Scene3DQualitySettings {
  readonly resolutionScale: number;
  readonly exposureBias: number;
  readonly fsr: Scene3DFsrMode;
  readonly upscalerMethod: Scene3DUpscalerMethod;
  readonly msaaSamples: Scene3DMsaaSamples;
  readonly aoLevel: Scene3DQualityLevel;
  readonly shadowMode: Scene3DShadowMode;
  readonly pomLevel: Scene3DQualityLevel;
  readonly bloomEnabled: boolean;
  readonly fsrSharpness: number;
}

export const SCENE3D_QUALITY_STORAGE_KEY = 'vibe-cs:scene3d-quality:v2';

const FSR_UPSCALE_RATIOS: Readonly<Record<Scene3DFsrMode, number>> = {
  off: 1.0,
  'native-aa': 1.0,
  'ultra-quality': 1.3,
  quality: 1.5,
  balanced: 1.7,
  performance: 2.0,
};

const FSR_MODE_SET: ReadonlySet<string> = new Set(SCENE3D_FSR_MODES);
const UPSCALER_METHOD_SET: ReadonlySet<string> = new Set(SCENE3D_UPSCALER_METHODS);
const QUALITY_LEVEL_SET: ReadonlySet<string> = new Set(SCENE3D_QUALITY_LEVELS);
const SHADOW_MODE_SET: ReadonlySet<string> = new Set(SCENE3D_SHADOW_MODES);

export function fsrRenderScale(mode: Scene3DFsrMode): number {
  return 1 / FSR_UPSCALE_RATIOS[mode];
}

export function isFsr3TemporalActive(
  settings: Pick<Scene3DQualitySettings, 'fsr' | 'upscalerMethod'>,
): boolean {
  return (
    settings.fsr !== 'off'
    && (settings.upscalerMethod === 'temporal' || settings.upscalerMethod === 'dlss')
  );
}

export const SCENE3D_QUALITY_PRESETS: Readonly<Record<Scene3DQualityPreset, Scene3DQualitySettings>> =
  Object.freeze({
    ultra: Object.freeze({
      resolutionScale: 1.25,
      exposureBias: 1.0,
      fsr: 'off',
      upscalerMethod: 'temporal',
      msaaSamples: 4,
      aoLevel: 'high',
      shadowMode: 'all',
      pomLevel: 'high',
      bloomEnabled: true,
      fsrSharpness: 0.2,
    }),
    high: Object.freeze({
      resolutionScale: 1.0,
      exposureBias: 1.0,
      fsr: 'off',
      upscalerMethod: 'dlss',
      msaaSamples: 4,
      aoLevel: 'high',
      shadowMode: 'all',
      pomLevel: 'high',
      bloomEnabled: true,
      fsrSharpness: 0.2,
    }),
    balanced: Object.freeze({
      resolutionScale: 1.0,
      exposureBias: 1.0,
      fsr: 'quality',
      upscalerMethod: 'dlss',
      msaaSamples: 1,
      aoLevel: 'medium',
      shadowMode: 'sun',
      pomLevel: 'medium',
      bloomEnabled: true,
      fsrSharpness: 0.25,
    }),
    performance: Object.freeze({
      resolutionScale: 1.0,
      exposureBias: 1.0,
      fsr: 'balanced',
      upscalerMethod: 'dlss',
      msaaSamples: 1,
      aoLevel: 'off',
      shadowMode: 'sun',
      pomLevel: 'off',
      bloomEnabled: false,
      fsrSharpness: 0.3,
    }),
  });

export const DEFAULT_SCENE3D_QUALITY: Scene3DQualitySettings = SCENE3D_QUALITY_PRESETS.high;

const PRESET_ENTRIES: readonly (readonly [Scene3DQualityPreset, Scene3DQualitySettings])[] =
  SCENE3D_QUALITY_PRESET_NAMES.map((name) => [name, SCENE3D_QUALITY_PRESETS[name]] as const);

function clampRounded(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(value * 100) / 100));
}

function sameSettings(a: Scene3DQualitySettings, b: Scene3DQualitySettings): boolean {
  return (
    Math.abs(a.resolutionScale - b.resolutionScale) < 1e-4
    && Math.abs(a.exposureBias - b.exposureBias) < 1e-4
    && a.fsr === b.fsr
    && a.upscalerMethod === b.upscalerMethod
    && a.msaaSamples === b.msaaSamples
    && a.aoLevel === b.aoLevel
    && a.shadowMode === b.shadowMode
    && a.pomLevel === b.pomLevel
    && a.bloomEnabled === b.bloomEnabled
    && Math.abs(a.fsrSharpness - b.fsrSharpness) < 1e-4
  );
}

function sanitizeSettings(
  raw: unknown,
  fallback: Scene3DQualitySettings = DEFAULT_SCENE3D_QUALITY,
): Scene3DQualitySettings {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return fallback;
  const candidate = raw as Partial<Scene3DQualitySettings>;
  const normalized: Scene3DQualitySettings = Object.freeze({
    resolutionScale:
      typeof candidate.resolutionScale === 'number' && Number.isFinite(candidate.resolutionScale)
        ? clampRounded(candidate.resolutionScale, 0.5, 1.5)
        : fallback.resolutionScale,
    exposureBias:
      typeof candidate.exposureBias === 'number' && Number.isFinite(candidate.exposureBias)
        ? clampRounded(candidate.exposureBias, 0.5, 2.0)
        : fallback.exposureBias,
    fsr:
      typeof candidate.fsr === 'string' && FSR_MODE_SET.has(candidate.fsr)
        ? candidate.fsr
        : fallback.fsr,
    upscalerMethod:
      typeof candidate.upscalerMethod === 'string' && UPSCALER_METHOD_SET.has(candidate.upscalerMethod)
        ? candidate.upscalerMethod
        : fallback.upscalerMethod,
    msaaSamples:
      candidate.msaaSamples === 1 || candidate.msaaSamples === 2 || candidate.msaaSamples === 4
        ? candidate.msaaSamples
        : fallback.msaaSamples,
    aoLevel:
      typeof candidate.aoLevel === 'string' && QUALITY_LEVEL_SET.has(candidate.aoLevel)
        ? candidate.aoLevel
        : fallback.aoLevel,
    shadowMode:
      typeof candidate.shadowMode === 'string' && SHADOW_MODE_SET.has(candidate.shadowMode)
        ? candidate.shadowMode
        : fallback.shadowMode,
    pomLevel:
      typeof candidate.pomLevel === 'string' && QUALITY_LEVEL_SET.has(candidate.pomLevel)
        ? candidate.pomLevel
        : fallback.pomLevel,
    bloomEnabled:
      typeof candidate.bloomEnabled === 'boolean' ? candidate.bloomEnabled : fallback.bloomEnabled,
    fsrSharpness:
      typeof candidate.fsrSharpness === 'number' && Number.isFinite(candidate.fsrSharpness)
        ? clampRounded(candidate.fsrSharpness, 0.0, 1.0)
        : fallback.fsrSharpness,
  });

  for (const [, preset] of PRESET_ENTRIES) {
    if (sameSettings(normalized, preset)) return preset;
  }
  return normalized;
}

interface Scene3DQualityStore {
  readonly settings: Scene3DQualitySettings;
}

let lastObservedRaw: string | null | undefined;

function readStorageRaw(name: string): string | null | undefined {
  try {
    return globalThis.localStorage === undefined ? undefined : globalThis.localStorage.getItem(name);
  } catch {
    return undefined;
  }
}

function parseRaw(raw: string | null): Scene3DQualitySettings {
  if (raw === null) return DEFAULT_SCENE3D_QUALITY;
  try {
    return sanitizeSettings(JSON.parse(raw));
  } catch {
    return DEFAULT_SCENE3D_QUALITY;
  }
}

const qualityStorage: PersistStorage<Scene3DQualityStore> = {
  getItem: (name): StorageValue<Scene3DQualityStore> | null => {
    const raw = readStorageRaw(name);
    lastObservedRaw = raw;
    if (raw === undefined || raw === null) return null;
    return { state: { settings: parseRaw(raw) }, version: 0 };
  },
  setItem: (name, value) => {
    const serialized = JSON.stringify(value.state.settings);
    try {
      globalThis.localStorage?.setItem(name, serialized);
      lastObservedRaw = serialized;
    } catch {
      // Ignore storage quota / privacy errors.
    }
  },
  removeItem: (name) => {
    try {
      globalThis.localStorage?.removeItem(name);
      lastObservedRaw = null;
    } catch {
      // Ignore storage errors.
    }
  },
};

const useScene3DQualityStore = create<Scene3DQualityStore>()(
  persist(
    () => ({ settings: DEFAULT_SCENE3D_QUALITY }),
    { name: SCENE3D_QUALITY_STORAGE_KEY, storage: qualityStorage },
  ),
);

if (typeof globalThis.addEventListener === 'function') {
  globalThis.addEventListener('storage', (event: StorageEvent) => {
    if (event.key !== null && event.key !== SCENE3D_QUALITY_STORAGE_KEY) return;
    const raw = event.key === null ? null : event.newValue;
    lastObservedRaw = raw;
    const next = parseRaw(raw);
    if (!sameSettings(useScene3DQualityStore.getState().settings, next)) {
      useScene3DQualityStore.setState({ settings: next });
    }
  });
}

export function getScene3DQuality(): Scene3DQualitySettings {
  const raw = readStorageRaw(SCENE3D_QUALITY_STORAGE_KEY);
  if (raw !== undefined && raw !== lastObservedRaw) {
    lastObservedRaw = raw;
    const next = parseRaw(raw);
    if (!sameSettings(useScene3DQualityStore.getState().settings, next)) {
      useScene3DQualityStore.setState({ settings: next });
    }
  }
  return useScene3DQualityStore.getState().settings;
}

export function setScene3DQuality(
  update:
    | Partial<Scene3DQualitySettings>
    | ((current: Scene3DQualitySettings) => Partial<Scene3DQualitySettings>),
): Scene3DQualitySettings {
  const previous = getScene3DQuality();
  const patch = typeof update === 'function' ? update(previous) : update;
  const next = sanitizeSettings(patch, previous);
  if (!sameSettings(previous, next)) {
    useScene3DQualityStore.setState({ settings: next });
  } else {
    qualityStorage.setItem(SCENE3D_QUALITY_STORAGE_KEY, { state: { settings: next }, version: 0 });
  }
  return useScene3DQualityStore.getState().settings;
}

export function resetScene3DQuality(): Scene3DQualitySettings {
  const previous = getScene3DQuality();
  if (!sameSettings(previous, DEFAULT_SCENE3D_QUALITY)) {
    useScene3DQualityStore.setState({ settings: DEFAULT_SCENE3D_QUALITY });
  }
  qualityStorage.removeItem(SCENE3D_QUALITY_STORAGE_KEY);
  return DEFAULT_SCENE3D_QUALITY;
}

export function detectScene3DQualityPreset(
  settings: Scene3DQualitySettings,
): Scene3DQualityPresetSelection {
  for (const [name, preset] of PRESET_ENTRIES) {
    if (sameSettings(settings, preset)) return name;
  }
  return 'custom';
}

export function toNativeRenderQuality(settings: Scene3DQualitySettings): NativeRenderQuality {
  return {
    resolutionScale: settings.resolutionScale,
    exposureBias: settings.exposureBias,
    msaaSamples: isFsr3TemporalActive(settings) ? 1 : settings.msaaSamples,
    aoLevel: settings.aoLevel,
    shadowMode: settings.shadowMode,
    pomLevel: settings.pomLevel,
    bloomEnabled: settings.bloomEnabled,
    fsrSharpness: settings.fsrSharpness,
    fsrMode: settings.fsr,
    upscalerMethod: settings.upscalerMethod,
  };
}

export function useScene3DQuality(): Scene3DQualitySettings {
  return useScene3DQualityStore((state) => state.settings);
}

export interface Scene3DUpscalerCapabilities {
  readonly fsr3Available: boolean;
  readonly dlssAvailable: boolean;
}

const DEFAULT_UPSCALER_CAPABILITIES: Scene3DUpscalerCapabilities = Object.freeze({
  fsr3Available: true,
  dlssAvailable: true,
});

export function useScene3DUpscalerCapabilities(enabled = true): Scene3DUpscalerCapabilities {
  const [caps, setCaps] = useState<Scene3DUpscalerCapabilities>(DEFAULT_UPSCALER_CAPABILITIES);
  useEffect(() => {
    if (!enabled) return;
    const api = getNativeScene3DApi();
    if (!api.available) return;
    let active = true;
    void api
      .info()
      .then((info) => {
        if (!active) return;
        setCaps({
          fsr3Available: info.fsr3Available ?? true,
          dlssAvailable: info.dlssAvailable ?? false,
        });
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [enabled]);
  return caps;
}
