import { useEffect, useState, useSyncExternalStore } from 'react';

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
export const SCENE3D_MSAA_SAMPLES = [1, 2, 4] as const;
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

export const SCENE3D_QUALITY_STORAGE_KEY = 'vibe-cs:scene3d-quality';

const FSR_UPSCALE_RATIOS: Readonly<Record<Scene3DFsrMode, number>> = {
  off: 1.0,
  'native-aa': 1.0,
  'ultra-quality': 1.3,
  quality: 1.5,
  balanced: 1.7,
  performance: 2.0,
};

const PRESET_SET: ReadonlySet<string> = new Set(SCENE3D_QUALITY_PRESET_NAMES);
const FSR_MODE_SET: ReadonlySet<string> = new Set(SCENE3D_FSR_MODES);
const UPSCALER_METHOD_SET: ReadonlySet<string> = new Set(SCENE3D_UPSCALER_METHODS);
const QUALITY_LEVEL_SET: ReadonlySet<string> = new Set(SCENE3D_QUALITY_LEVELS);
const SHADOW_MODE_SET: ReadonlySet<string> = new Set(SCENE3D_SHADOW_MODES);

export function isScene3DQualityPreset(value: unknown): value is Scene3DQualityPreset {
  return typeof value === 'string' && PRESET_SET.has(value);
}

export function isScene3DFsrMode(value: unknown): value is Scene3DFsrMode {
  return typeof value === 'string' && FSR_MODE_SET.has(value);
}

export function isScene3DUpscalerMethod(value: unknown): value is Scene3DUpscalerMethod {
  return typeof value === 'string' && UPSCALER_METHOD_SET.has(value);
}

export function isScene3DQualityLevel(value: unknown): value is Scene3DQualityLevel {
  return typeof value === 'string' && QUALITY_LEVEL_SET.has(value);
}

export function isScene3DShadowMode(value: unknown): value is Scene3DShadowMode {
  return typeof value === 'string' && SHADOW_MODE_SET.has(value);
}

export function isScene3DMsaaSamples(value: unknown): value is Scene3DMsaaSamples {
  return value === 1 || value === 2 || value === 4;
}

export function fsrUpscaleRatio(mode: Scene3DFsrMode): number {
  return FSR_UPSCALE_RATIOS[mode];
}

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
      upscalerMethod: 'temporal',
      msaaSamples: 4,
      aoLevel: 'medium',
      shadowMode: 'all',
      pomLevel: 'high',
      bloomEnabled: true,
      fsrSharpness: 0.2,
    }),
    balanced: Object.freeze({
      resolutionScale: 1.0,
      exposureBias: 1.0,
      fsr: 'quality',
      upscalerMethod: 'temporal',
      msaaSamples: 2,
      aoLevel: 'medium',
      shadowMode: 'sun',
      pomLevel: 'medium',
      bloomEnabled: true,
      fsrSharpness: 0.25,
    }),
    performance: Object.freeze({
      resolutionScale: 1.0,
      exposureBias: 1.0,
      fsr: 'performance',
      upscalerMethod: 'temporal',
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
  const resolutionScale =
    typeof candidate.resolutionScale === 'number' && Number.isFinite(candidate.resolutionScale)
      ? clampRounded(candidate.resolutionScale, 0.5, 1.5)
      : fallback.resolutionScale;
  const exposureBias =
    typeof candidate.exposureBias === 'number' && Number.isFinite(candidate.exposureBias)
      ? clampRounded(candidate.exposureBias, 0.5, 2.0)
      : fallback.exposureBias;
  const fsr: Scene3DFsrMode = isScene3DFsrMode(candidate.fsr) ? candidate.fsr : fallback.fsr;
  const upscalerMethod: Scene3DUpscalerMethod = isScene3DUpscalerMethod(candidate.upscalerMethod)
    ? candidate.upscalerMethod
    : fallback.upscalerMethod;
  const msaaSamples: Scene3DMsaaSamples = isScene3DMsaaSamples(candidate.msaaSamples)
    ? candidate.msaaSamples
    : fallback.msaaSamples;
  const aoLevel: Scene3DQualityLevel = isScene3DQualityLevel(candidate.aoLevel)
    ? candidate.aoLevel
    : fallback.aoLevel;
  const shadowMode: Scene3DShadowMode = isScene3DShadowMode(candidate.shadowMode)
    ? candidate.shadowMode
    : fallback.shadowMode;
  const pomLevel: Scene3DQualityLevel = isScene3DQualityLevel(candidate.pomLevel)
    ? candidate.pomLevel
    : fallback.pomLevel;
  const bloomEnabled =
    typeof candidate.bloomEnabled === 'boolean' ? candidate.bloomEnabled : fallback.bloomEnabled;
  const fsrSharpness =
    typeof candidate.fsrSharpness === 'number' && Number.isFinite(candidate.fsrSharpness)
      ? clampRounded(candidate.fsrSharpness, 0.0, 1.0)
      : fallback.fsrSharpness;

  const normalized: Scene3DQualitySettings = Object.freeze({
    resolutionScale,
    exposureBias,
    fsr,
    upscalerMethod,
    msaaSamples,
    aoLevel,
    shadowMode,
    pomLevel,
    bloomEnabled,
    fsrSharpness,
  });

  for (const [, preset] of PRESET_ENTRIES) {
    if (sameSettings(normalized, preset)) return preset;
  }
  return normalized;
}

function parseStoredQuality(raw: string | null): Scene3DQualitySettings {
  if (raw === null) return DEFAULT_SCENE3D_QUALITY;
  try {
    return sanitizeSettings(JSON.parse(raw), DEFAULT_SCENE3D_QUALITY);
  } catch {
    return DEFAULT_SCENE3D_QUALITY;
  }
}

function readStorageRaw(): string | null | undefined {
  try {
    const storage = globalThis.localStorage;
    return storage === undefined ? undefined : storage.getItem(SCENE3D_QUALITY_STORAGE_KEY);
  } catch {
    return undefined;
  }
}

let initialized = false;
let currentSettings: Scene3DQualitySettings = DEFAULT_SCENE3D_QUALITY;
let lastObservedRaw: string | null | undefined = undefined;
let storageListenerAttached = false;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) listener();
}

function handleStorageEvent(event: StorageEvent): void {
  if (event.key !== null && event.key !== SCENE3D_QUALITY_STORAGE_KEY) return;
  const raw = event.key === null ? null : event.newValue;
  const next = parseStoredQuality(raw);
  lastObservedRaw = raw;
  initialized = true;
  if (!sameSettings(currentSettings, next)) {
    currentSettings = next;
    notify();
  }
}

export function getScene3DQuality(): Scene3DQualitySettings {
  const raw = readStorageRaw();
  if (!initialized) {
    currentSettings = raw === undefined ? DEFAULT_SCENE3D_QUALITY : parseStoredQuality(raw);
    lastObservedRaw = raw;
    initialized = true;
    return currentSettings;
  }
  if (raw !== undefined && raw !== lastObservedRaw) {
    const next = parseStoredQuality(raw);
    lastObservedRaw = raw;
    if (!sameSettings(currentSettings, next)) {
      currentSettings = next;
    }
  }
  return currentSettings;
}

export function setScene3DQuality(
  update: Partial<Scene3DQualitySettings> | ((current: Scene3DQualitySettings) => Partial<Scene3DQualitySettings>),
): Scene3DQualitySettings {
  const previous = getScene3DQuality();
  const patch = typeof update === 'function' ? update(previous) : update;
  const next = sanitizeSettings(patch, previous);
  const changed = !sameSettings(previous, next);
  currentSettings = next;
  const serialized = JSON.stringify(next);
  try {
    globalThis.localStorage?.setItem(SCENE3D_QUALITY_STORAGE_KEY, serialized);
    lastObservedRaw = serialized;
  } catch {
    // Ignore storage quota / privacy errors.
  }
  if (changed) {
    notify();
  }
  return currentSettings;
}

export function resetScene3DQuality(): Scene3DQualitySettings {
  const previous = getScene3DQuality();
  const changed = !sameSettings(previous, DEFAULT_SCENE3D_QUALITY);
  currentSettings = DEFAULT_SCENE3D_QUALITY;
  try {
    globalThis.localStorage?.removeItem(SCENE3D_QUALITY_STORAGE_KEY);
    lastObservedRaw = null;
  } catch {
    // Ignore storage errors.
  }
  if (changed) {
    notify();
  }
  return currentSettings;
}

export function detectScene3DQualityPreset(settings: Scene3DQualitySettings): Scene3DQualityPresetSelection {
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

export function subscribeScene3DQuality(listener: () => void): () => void {
  listeners.add(listener);
  if (!storageListenerAttached && typeof globalThis.addEventListener === 'function') {
    globalThis.addEventListener('storage', handleStorageEvent);
    storageListenerAttached = true;
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && storageListenerAttached && typeof globalThis.removeEventListener === 'function') {
      globalThis.removeEventListener('storage', handleStorageEvent);
      storageListenerAttached = false;
    }
  };
}

export function useScene3DQuality(): Scene3DQualitySettings {
  return useSyncExternalStore(subscribeScene3DQuality, getScene3DQuality, () => DEFAULT_SCENE3D_QUALITY);
}

export interface Scene3DUpscalerCapabilities {
  readonly fsr3Available: boolean;
  readonly dlssAvailable: boolean;
}

const DEFAULT_UPSCALER_CAPABILITIES: Scene3DUpscalerCapabilities = Object.freeze({
  fsr3Available: true,
  dlssAvailable: true,
});

export function useScene3DUpscalerCapabilities(): Scene3DUpscalerCapabilities {
  const [caps, setCaps] = useState<Scene3DUpscalerCapabilities>(DEFAULT_UPSCALER_CAPABILITIES);
  useEffect(() => {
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
  }, []);
  return caps;
}
