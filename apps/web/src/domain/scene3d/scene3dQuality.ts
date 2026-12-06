import { useSyncExternalStore } from 'react';

export type Scene3DUpscalerMethod = 'temporal' | 'spatial';
export type Scene3DFsrMode = 'off' | 'ultra-quality' | 'quality' | 'balanced' | 'performance';
export type Scene3DMsaaMode = 'off' | '2x' | '4x';
export type Scene3DDynamicShadowsMode = 'sun' | 'all';
export type Scene3DQualityLevel = 'off' | 'medium' | 'high';
export type Scene3DQualityPreset = 'ultra' | 'high' | 'balanced' | 'performance';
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

export const SCENE3D_QUALITY_STORAGE_KEY = 'vibe-cs:scene3d-quality';

const UPSCALER_METHODS: ReadonlySet<string> = new Set<Scene3DUpscalerMethod>([
  'temporal',
  'spatial',
]);

const FSR_MODES: ReadonlySet<string> = new Set<Scene3DFsrMode>([
  'off',
  'ultra-quality',
  'quality',
  'balanced',
  'performance',
]);

const MSAA_MODES: ReadonlySet<string> = new Set<Scene3DMsaaMode>(['off', '2x', '4x']);

const DYNAMIC_SHADOW_MODES: ReadonlySet<string> = new Set<Scene3DDynamicShadowsMode>(['sun', 'all']);

const QUALITY_LEVELS: ReadonlySet<string> = new Set<Scene3DQualityLevel>(['off', 'medium', 'high']);

export const SCENE3D_QUALITY_PRESETS: Readonly<Record<Scene3DQualityPreset, Scene3DQualitySettings>> =
  Object.freeze({
    ultra: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'off',
      fsrSharpness: 0.2,
      msaa: '4x',
      dynamicShadows: 'all',
      ambientOcclusion: 'high',
      parallaxOcclusion: 'high',
    }),
    high: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'ultra-quality',
      fsrSharpness: 0.2,
      msaa: '2x',
      dynamicShadows: 'all',
      ambientOcclusion: 'medium',
      parallaxOcclusion: 'high',
    }),
    balanced: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'quality',
      fsrSharpness: 0.2,
      msaa: '2x',
      dynamicShadows: 'sun',
      ambientOcclusion: 'medium',
      parallaxOcclusion: 'medium',
    }),
    performance: Object.freeze({
      upscalerMethod: 'temporal',
      fsr: 'balanced',
      fsrSharpness: 0.25,
      msaa: 'off',
      dynamicShadows: 'sun',
      ambientOcclusion: 'off',
      parallaxOcclusion: 'off',
    }),
  });

export const DEFAULT_SCENE3D_QUALITY: Scene3DQualitySettings = SCENE3D_QUALITY_PRESETS.high;

const PRESET_ENTRIES: readonly (readonly [Scene3DQualityPreset, Scene3DQualitySettings])[] = [
  ['ultra', SCENE3D_QUALITY_PRESETS.ultra],
  ['high', SCENE3D_QUALITY_PRESETS.high],
  ['balanced', SCENE3D_QUALITY_PRESETS.balanced],
  ['performance', SCENE3D_QUALITY_PRESETS.performance],
];

function clampSharpness(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_SCENE3D_QUALITY.fsrSharpness;
  return Math.max(0, Math.min(1, value));
}

function sameSettings(a: Scene3DQualitySettings, b: Scene3DQualitySettings): boolean {
  return (
    a.upscalerMethod === b.upscalerMethod &&
    a.fsr === b.fsr &&
    Math.abs(a.fsrSharpness - b.fsrSharpness) < 1e-6 &&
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
  const upscalerMethod: Scene3DUpscalerMethod =
    typeof candidate.upscalerMethod === 'string' && UPSCALER_METHODS.has(candidate.upscalerMethod)
      ? candidate.upscalerMethod
      : fallback.upscalerMethod;
  const fsr: Scene3DFsrMode =
    typeof candidate.fsr === 'string' && FSR_MODES.has(candidate.fsr)
      ? candidate.fsr
      : fallback.fsr;
  const fsrSharpness =
    typeof candidate.fsrSharpness === 'number' && Number.isFinite(candidate.fsrSharpness)
      ? clampSharpness(candidate.fsrSharpness)
      : fallback.fsrSharpness;
  const msaa: Scene3DMsaaMode =
    typeof candidate.msaa === 'string' && MSAA_MODES.has(candidate.msaa)
      ? candidate.msaa
      : fallback.msaa;
  const dynamicShadows: Scene3DDynamicShadowsMode =
    typeof candidate.dynamicShadows === 'string' && DYNAMIC_SHADOW_MODES.has(candidate.dynamicShadows)
      ? candidate.dynamicShadows
      : fallback.dynamicShadows;
  const ambientOcclusion: Scene3DQualityLevel =
    typeof candidate.ambientOcclusion === 'string' && QUALITY_LEVELS.has(candidate.ambientOcclusion)
      ? candidate.ambientOcclusion
      : fallback.ambientOcclusion;
  const parallaxOcclusion: Scene3DQualityLevel =
    typeof candidate.parallaxOcclusion === 'string' && QUALITY_LEVELS.has(candidate.parallaxOcclusion)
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

function parseStoredQuality(raw: string | null): Scene3DQualitySettings {
  if (raw === null) return DEFAULT_SCENE3D_QUALITY;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return DEFAULT_SCENE3D_QUALITY;
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    return DEFAULT_SCENE3D_QUALITY;
  }
  const record = parsed as Record<string, unknown>;
  // Strict validation: every persisted field must be valid; fall back to defaults otherwise.
  if (
    typeof record.upscalerMethod !== 'string' || !UPSCALER_METHODS.has(record.upscalerMethod) ||
    typeof record.fsr !== 'string' || !FSR_MODES.has(record.fsr) ||
    typeof record.fsrSharpness !== 'number' || !Number.isFinite(record.fsrSharpness) ||
    record.fsrSharpness < 0 || record.fsrSharpness > 1 ||
    typeof record.msaa !== 'string' || !MSAA_MODES.has(record.msaa) ||
    typeof record.dynamicShadows !== 'string' || !DYNAMIC_SHADOW_MODES.has(record.dynamicShadows) ||
    typeof record.ambientOcclusion !== 'string' || !QUALITY_LEVELS.has(record.ambientOcclusion) ||
    typeof record.parallaxOcclusion !== 'string' || !QUALITY_LEVELS.has(record.parallaxOcclusion)
  ) {
    return DEFAULT_SCENE3D_QUALITY;
  }
  return normalizeSettings(
    {
      upscalerMethod: record.upscalerMethod as Scene3DUpscalerMethod,
      fsr: record.fsr as Scene3DFsrMode,
      fsrSharpness: record.fsrSharpness,
      msaa: record.msaa as Scene3DMsaaMode,
      dynamicShadows: record.dynamicShadows as Scene3DDynamicShadowsMode,
      ambientOcclusion: record.ambientOcclusion as Scene3DQualityLevel,
      parallaxOcclusion: record.parallaxOcclusion as Scene3DQualityLevel,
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
  return 'custom';
}

export function fsrUpscaleRatio(mode: Scene3DFsrMode): number {
  switch (mode) {
    case 'off': return 1;
    case 'ultra-quality': return 1.3;
    case 'quality': return 1.5;
    case 'balanced': return 1.7;
    case 'performance': return 2;
  }
}

export function fsrRenderScale(mode: Scene3DFsrMode): number {
  return 1 / fsrUpscaleRatio(mode);
}

export function msaaSamplesForMode(mode: Scene3DMsaaMode): number {
  switch (mode) {
    case 'off': return 0;
    case '2x': return 2;
    case '4x': return 4;
  }
}

export function aoStrengthForLevel(level: Scene3DQualityLevel): number {
  switch (level) {
    case 'off': return 0;
    case 'medium': return 0.35;
    case 'high': return 0.55;
  }
}

export function pomStrengthForLevel(level: Scene3DQualityLevel): number {
  switch (level) {
    case 'off': return 0;
    case 'medium': return 0.65;
    case 'high': return 1.0;
  }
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
  return useSyncExternalStore(
    subscribeScene3DQuality,
    getScene3DQuality,
    () => DEFAULT_SCENE3D_QUALITY,
  );
}
