import { useSyncExternalStore } from 'react';

export const SCENE3D_UPSCALER_METHODS = ['temporal', 'spatial'] as const;
export const SCENE3D_FSR_MODES = ['off', 'ultra-quality', 'quality', 'balanced', 'performance'] as const;
export const SCENE3D_MSAA_MODES = ['off', '2x', '4x'] as const;
export const SCENE3D_DYNAMIC_SHADOW_MODES = ['sun', 'all'] as const;
export const SCENE3D_QUALITY_LEVELS = ['off', 'medium', 'high'] as const;
export const SCENE3D_QUALITY_PRESET_NAMES = ['ultra', 'high', 'balanced', 'performance'] as const;

export type Scene3DUpscalerMethod = (typeof SCENE3D_UPSCALER_METHODS)[number];
export type Scene3DFsrMode = (typeof SCENE3D_FSR_MODES)[number];
export type Scene3DMsaaMode = (typeof SCENE3D_MSAA_MODES)[number];
export type Scene3DDynamicShadowsMode = (typeof SCENE3D_DYNAMIC_SHADOW_MODES)[number];
export type Scene3DQualityLevel = (typeof SCENE3D_QUALITY_LEVELS)[number];
export type Scene3DQualityPreset = (typeof SCENE3D_QUALITY_PRESET_NAMES)[number];
export type Scene3DQualityPresetSelection = Scene3DQualityPreset | 'custom';

export interface Scene3DQualitySettings {
  readonly upscalerMethod: Scene3DUpscalerMethod;
  readonly fsr: Scene3DFsrMode;
  readonly fsrSharpness: number;
  readonly msaa: Scene3DMsaaMode;
  readonly dynamicShadows: Scene3DDynamicShadowsMode;
  readonly ambientOcclusion: Scene3DQualityLevel;
  readonly parallaxOcclusion: Scene3DQualityLevel;
}

const SCENE3D_QUALITY_CONFIG = {
  storageKey: 'vibe-cs:scene3d-quality',
  storageEventName: 'storage',
  customPreset: 'custom',
  sharpness: {
    min: 0,
    max: 1,
    epsilon: 1e-6,
    standard: 0.2,
    performance: 0.25,
  },
  fsrUpscaleRatios: {
    off: 1,
    'ultra-quality': 1.3,
    quality: 1.5,
    balanced: 1.7,
    performance: 2,
  } satisfies Record<Scene3DFsrMode, number>,
  msaaSamples: {
    off: 0,
    '2x': 2,
    '4x': 4,
  } satisfies Record<Scene3DMsaaMode, number>,
  aoStrengths: {
    off: 0,
    medium: 0.35,
    high: 0.55,
  } satisfies Record<Scene3DQualityLevel, number>,
  pomStrengths: {
    off: 0,
    medium: 0.65,
    high: 1.0,
  } satisfies Record<Scene3DQualityLevel, number>,
} as const;

export const SCENE3D_QUALITY_STORAGE_KEY = SCENE3D_QUALITY_CONFIG.storageKey;

const UPSCALER_METHOD_SET: ReadonlySet<string> = new Set(SCENE3D_UPSCALER_METHODS);
const FSR_MODE_SET: ReadonlySet<string> = new Set(SCENE3D_FSR_MODES);
const MSAA_MODE_SET: ReadonlySet<string> = new Set(SCENE3D_MSAA_MODES);
const DYNAMIC_SHADOW_MODE_SET: ReadonlySet<string> = new Set(SCENE3D_DYNAMIC_SHADOW_MODES);
const QUALITY_LEVEL_SET: ReadonlySet<string> = new Set(SCENE3D_QUALITY_LEVELS);
const QUALITY_PRESET_SET: ReadonlySet<string> = new Set(SCENE3D_QUALITY_PRESET_NAMES);

export function isScene3DUpscalerMethod(value: unknown): value is Scene3DUpscalerMethod {
  return typeof value === 'string' && UPSCALER_METHOD_SET.has(value);
}

export function isScene3DFsrMode(value: unknown): value is Scene3DFsrMode {
  return typeof value === 'string' && FSR_MODE_SET.has(value);
}

export function isScene3DMsaaMode(value: unknown): value is Scene3DMsaaMode {
  return typeof value === 'string' && MSAA_MODE_SET.has(value);
}

export function isScene3DDynamicShadowsMode(value: unknown): value is Scene3DDynamicShadowsMode {
  return typeof value === 'string' && DYNAMIC_SHADOW_MODE_SET.has(value);
}

export function isScene3DQualityLevel(value: unknown): value is Scene3DQualityLevel {
  return typeof value === 'string' && QUALITY_LEVEL_SET.has(value);
}

export function isScene3DQualityPreset(value: unknown): value is Scene3DQualityPreset {
  return typeof value === 'string' && QUALITY_PRESET_SET.has(value);
}

export const SCENE3D_QUALITY_PRESETS: Readonly<Record<Scene3DQualityPreset, Scene3DQualitySettings>> =
  Object.freeze({
    ultra: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'off',
      fsrSharpness: SCENE3D_QUALITY_CONFIG.sharpness.standard,
      msaa: '4x',
      dynamicShadows: 'all',
      ambientOcclusion: 'high',
      parallaxOcclusion: 'high',
    }),
    high: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'ultra-quality',
      fsrSharpness: SCENE3D_QUALITY_CONFIG.sharpness.standard,
      msaa: '2x',
      dynamicShadows: 'all',
      ambientOcclusion: 'medium',
      parallaxOcclusion: 'high',
    }),
    balanced: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'quality',
      fsrSharpness: SCENE3D_QUALITY_CONFIG.sharpness.standard,
      msaa: '2x',
      dynamicShadows: 'sun',
      ambientOcclusion: 'medium',
      parallaxOcclusion: 'medium',
    }),
    performance: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'balanced',
      fsrSharpness: SCENE3D_QUALITY_CONFIG.sharpness.performance,
      msaa: 'off',
      dynamicShadows: 'sun',
      ambientOcclusion: 'off',
      parallaxOcclusion: 'off',
    }),
  });

export const DEFAULT_SCENE3D_QUALITY: Scene3DQualitySettings = SCENE3D_QUALITY_PRESETS.high;

const PRESET_ENTRIES: readonly (readonly [Scene3DQualityPreset, Scene3DQualitySettings])[] =
  SCENE3D_QUALITY_PRESET_NAMES.map((name) => [name, SCENE3D_QUALITY_PRESETS[name]] as const);

function clampSharpness(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_SCENE3D_QUALITY.fsrSharpness;
  return Math.max(SCENE3D_QUALITY_CONFIG.sharpness.min, Math.min(SCENE3D_QUALITY_CONFIG.sharpness.max, value));
}

function sameSettings(a: Scene3DQualitySettings, b: Scene3DQualitySettings): boolean {
  return (
    a.upscalerMethod === b.upscalerMethod &&
    a.fsr === b.fsr &&
    Math.abs(a.fsrSharpness - b.fsrSharpness) < SCENE3D_QUALITY_CONFIG.sharpness.epsilon &&
    a.msaa === b.msaa &&
    a.dynamicShadows === b.dynamicShadows &&
    a.ambientOcclusion === b.ambientOcclusion &&
    a.parallaxOcclusion === b.parallaxOcclusion
  );
}

function normalizeSettings(
  candidate: Partial<Scene3DQualitySettings>,
  fallback: Scene3DQualitySettings,
): Scene3DQualitySettings {
  const upscalerMethod: Scene3DUpscalerMethod = isScene3DUpscalerMethod(candidate.upscalerMethod)
    ? candidate.upscalerMethod
    : fallback.upscalerMethod;
  const fsr: Scene3DFsrMode = isScene3DFsrMode(candidate.fsr)
    ? candidate.fsr
    : fallback.fsr;
  const fsrSharpness =
    typeof candidate.fsrSharpness === 'number' && Number.isFinite(candidate.fsrSharpness)
      ? clampSharpness(candidate.fsrSharpness)
      : fallback.fsrSharpness;
  const msaa: Scene3DMsaaMode = isScene3DMsaaMode(candidate.msaa)
    ? candidate.msaa
    : fallback.msaa;
  const dynamicShadows: Scene3DDynamicShadowsMode = isScene3DDynamicShadowsMode(candidate.dynamicShadows)
    ? candidate.dynamicShadows
    : fallback.dynamicShadows;
  const ambientOcclusion: Scene3DQualityLevel = isScene3DQualityLevel(candidate.ambientOcclusion)
    ? candidate.ambientOcclusion
    : fallback.ambientOcclusion;
  const parallaxOcclusion: Scene3DQualityLevel = isScene3DQualityLevel(candidate.parallaxOcclusion)
    ? candidate.parallaxOcclusion
    : fallback.parallaxOcclusion;

  const normalized: Scene3DQualitySettings = Object.freeze({
    upscalerMethod,
    fsr,
    fsrSharpness,
    msaa,
    dynamicShadows,
    ambientOcclusion,
    parallaxOcclusion,
  });

  for (const [, preset] of PRESET_ENTRIES) {
    if (sameSettings(normalized, preset)) return preset;
  }
  return normalized;
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function parseStoredQuality(raw: string | null): Scene3DQualitySettings {
  if (raw === null) return DEFAULT_SCENE3D_QUALITY;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return DEFAULT_SCENE3D_QUALITY;
  }
  if (!isPlainRecord(parsed)) {
    return DEFAULT_SCENE3D_QUALITY;
  }
  // Strict validation: every persisted field must be valid; fall back to defaults otherwise.
  const { upscalerMethod, fsr, fsrSharpness, msaa, dynamicShadows, ambientOcclusion, parallaxOcclusion } = parsed;
  if (
    !isScene3DUpscalerMethod(upscalerMethod) ||
    !isScene3DFsrMode(fsr) ||
    typeof fsrSharpness !== 'number' || !Number.isFinite(fsrSharpness) ||
    fsrSharpness < SCENE3D_QUALITY_CONFIG.sharpness.min ||
    fsrSharpness > SCENE3D_QUALITY_CONFIG.sharpness.max ||
    !isScene3DMsaaMode(msaa) ||
    !isScene3DDynamicShadowsMode(dynamicShadows) ||
    !isScene3DQualityLevel(ambientOcclusion) ||
    !isScene3DQualityLevel(parallaxOcclusion)
  ) {
    return DEFAULT_SCENE3D_QUALITY;
  }
  return normalizeSettings(
    {
      upscalerMethod,
      fsr,
      fsrSharpness,
      msaa,
      dynamicShadows,
      ambientOcclusion,
      parallaxOcclusion,
    },
    DEFAULT_SCENE3D_QUALITY,
  );
}

export function detectScene3DQualityPreset(
  settings: Scene3DQualitySettings,
): Scene3DQualityPresetSelection {
  for (const [name, preset] of PRESET_ENTRIES) {
    if (sameSettings(settings, preset)) return name;
  }
  return SCENE3D_QUALITY_CONFIG.customPreset;
}

export function fsrUpscaleRatio(mode: Scene3DFsrMode): number {
  return SCENE3D_QUALITY_CONFIG.fsrUpscaleRatios[mode];
}

export function fsrRenderScale(mode: Scene3DFsrMode): number {
  return 1 / fsrUpscaleRatio(mode);
}

export function msaaSamplesForMode(mode: Scene3DMsaaMode): number {
  return SCENE3D_QUALITY_CONFIG.msaaSamples[mode];
}

export function aoStrengthForLevel(level: Scene3DQualityLevel): number {
  return SCENE3D_QUALITY_CONFIG.aoStrengths[level];
}

export function pomStrengthForLevel(level: Scene3DQualityLevel): number {
  return SCENE3D_QUALITY_CONFIG.pomStrengths[level];
}

const listeners = new Set<() => void>();
let initialized = false;
let currentQuality: Scene3DQualitySettings = DEFAULT_SCENE3D_QUALITY;
let lastObservedRaw: string | null | undefined = undefined;
let storageListenerAttached = false;

function readStorageRaw(): string | null | undefined {
  try {
    return globalThis.localStorage?.getItem(SCENE3D_QUALITY_STORAGE_KEY) ?? null;
  } catch {
    return undefined;
  }
}

function notifyListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

function handleStorageEvent(event: StorageEvent): void {
  if (event.key !== null && event.key !== SCENE3D_QUALITY_STORAGE_KEY) return;
  const raw = event.key === null ? null : event.newValue;
  const next = parseStoredQuality(raw);
  lastObservedRaw = raw;
  initialized = true;
  if (!sameSettings(currentQuality, next)) {
    currentQuality = next;
    notifyListeners();
  }
}

export function getScene3DQuality(): Scene3DQualitySettings {
  const raw = readStorageRaw();
  if (!initialized) {
    currentQuality = raw === undefined ? DEFAULT_SCENE3D_QUALITY : parseStoredQuality(raw);
    lastObservedRaw = raw;
    initialized = true;
    return currentQuality;
  }
  if (raw !== undefined && raw !== lastObservedRaw) {
    const next = parseStoredQuality(raw);
    lastObservedRaw = raw;
    if (!sameSettings(currentQuality, next)) {
      currentQuality = next;
    }
  }
  return currentQuality;
}

export function setScene3DQuality(
  update: Partial<Scene3DQualitySettings> | ((current: Scene3DQualitySettings) => Scene3DQualitySettings),
): Scene3DQualitySettings {
  const previous = getScene3DQuality();
  const patch = typeof update === 'function' ? update(previous) : update;
  const next = normalizeSettings(patch, previous);
  const changed = !sameSettings(previous, next);
  currentQuality = next;
  const serialized = JSON.stringify(next);
  try {
    globalThis.localStorage?.setItem(SCENE3D_QUALITY_STORAGE_KEY, serialized);
    lastObservedRaw = serialized;
  } catch {
    // Keep the updated quality settings in memory when storage is unavailable.
  }
  if (changed) {
    notifyListeners();
  }
  return currentQuality;
}

export function resetScene3DQuality(): Scene3DQualitySettings {
  const previous = getScene3DQuality();
  const changed = !sameSettings(previous, DEFAULT_SCENE3D_QUALITY);
  currentQuality = DEFAULT_SCENE3D_QUALITY;
  try {
    globalThis.localStorage?.removeItem(SCENE3D_QUALITY_STORAGE_KEY);
    lastObservedRaw = null;
  } catch {
    // Keep the reset state in memory when storage is unavailable.
  }
  if (changed) {
    notifyListeners();
  }
  return currentQuality;
}

export function subscribeScene3DQuality(listener: () => void): () => void {
  listeners.add(listener);
  if (!storageListenerAttached && typeof globalThis.addEventListener === 'function') {
    globalThis.addEventListener(SCENE3D_QUALITY_CONFIG.storageEventName, handleStorageEvent);
    storageListenerAttached = true;
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && storageListenerAttached && typeof globalThis.removeEventListener === 'function') {
      globalThis.removeEventListener(SCENE3D_QUALITY_CONFIG.storageEventName, handleStorageEvent);
      storageListenerAttached = false;
    }
  };
}

export function useScene3DQuality(): Scene3DQualitySettings {
  return useSyncExternalStore(
    subscribeScene3DQuality,
    getScene3DQuality,
    () => DEFAULT_SCENE3D_QUALITY,
  );
}
