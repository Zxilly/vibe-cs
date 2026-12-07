/** Typed Tauri IPC bridge to the offscreen native Rust Vulkan/DX12 wgpu 3D renderer. */

import type { Scene3DMode } from './types';

export type NativeQualityLevel = 'off' | 'medium' | 'high';
export type NativeShadowMode = 'sun' | 'all';
export type NativeMsaaSamples = 1 | 2 | 4;

export interface NativeRendererInfo {
  readonly adapterName: string;
  readonly backend: string;
  readonly hasPipelineCache: boolean;
  readonly pipelineCompileMs: number;
  readonly loadedMap: string | null;
  readonly mapUploadMs: number | null;
}

export interface NativeRenderQuality {
  readonly resolutionScale: number;
  readonly exposureBias: number;
  readonly msaaSamples: NativeMsaaSamples;
  readonly aoLevel: NativeQualityLevel;
  readonly shadowMode: NativeShadowMode;
  readonly pomLevel: NativeQualityLevel;
  readonly bloomEnabled: boolean;
  readonly fsrSharpness: number;
}

export interface NativePlayerState {
  readonly id: string;
  readonly team: string;
  readonly alive: boolean;
  readonly position: readonly [number, number, number];
  readonly yaw: number;
  readonly pitch: number;
  readonly duck: number;
  readonly health: number;
  readonly weapon: string | null;
  readonly hasC4: boolean;
}

export interface NativeUtilityState {
  readonly kind: string;
  readonly position: readonly [number, number, number];
  readonly radius: number;
  readonly alpha: number;
  readonly flying: boolean;
}

export interface NativeTracerState {
  readonly start: readonly [number, number, number];
  readonly end: readonly [number, number, number];
  readonly alpha: number;
}

export interface NativeBombState {
  readonly position: readonly [number, number, number];
  readonly phase: string;
}

export interface NativeCameraSample {
  readonly tick: number;
  readonly position: readonly [number, number, number];
  readonly quaternion?: readonly [number, number, number, number];
  readonly yaw: number;
  readonly pitch: number;
  readonly fov: number;
  readonly hasIssue?: boolean;
}

export interface NativePropState {
  readonly entityIndex: number;
  readonly kind: string;
  readonly spawnOrigin: readonly [number, number, number];
  readonly name: string | null;
  readonly visible: boolean;
  readonly angles: readonly [number, number, number];
}

export interface NativeSceneFrameSnapshot {
  readonly tick: number;
  readonly tickRate: number;
  readonly mode: Scene3DMode | null;
  readonly selectedPlayerId: string | null;
  readonly showPlayers: boolean;
  readonly showUtilities: boolean;
  readonly showBomb: boolean;
  readonly cutaway: boolean;
  readonly cameraAspectRatio: number | null;
  readonly cameraPose: NativeCameraSample | null;
  readonly cameraPath: readonly NativeCameraSample[];
  readonly players: readonly NativePlayerState[];
  readonly utilities: readonly NativeUtilityState[];
  readonly tracers: readonly NativeTracerState[];
  readonly bomb: NativeBombState | null;
  readonly dynamicProps: readonly NativePropState[];
}

export type NativeCameraInput =
  | { readonly kind: 'orbit'; readonly dx: number; readonly dy: number }
  | { readonly kind: 'pan'; readonly dx: number; readonly dy: number }
  | { readonly kind: 'zoom'; readonly delta: number }
  | { readonly kind: 'move'; readonly forward: number; readonly right: number; readonly up: number; readonly dt: number }
  | { readonly kind: 'setMode'; readonly mode: Scene3DMode }
  | { readonly kind: 'reset' };

export interface NativeScene3DApi {
  readonly available: boolean;
  readonly info: () => Promise<NativeRendererInfo>;
  readonly createViewport: (viewportId: string) => Promise<void>;
  readonly destroyViewport: (viewportId: string) => Promise<void>;
  readonly renderFrame: (viewportId: string, width: number, height: number) => Promise<ArrayBuffer>;
  readonly loadMap: (mapName: string) => Promise<number>;
  readonly unloadMap: () => Promise<void>;
  readonly setFrame: (viewportId: string, snapshot: NativeSceneFrameSnapshot) => Promise<void>;
  readonly cameraInput: (viewportId: string, input: NativeCameraInput) => Promise<void>;
  readonly setQuality: (viewportId: string, quality: NativeRenderQuality) => Promise<void>;
  readonly pickPlayer: (viewportId: string, u: number, v: number) => Promise<string | null>;
}

interface TauriInternals {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}

function getTauriInternals(): TauriInternals | null {
  if (typeof window === 'undefined') return null;
  const internals = (window as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
  return typeof internals?.invoke === 'function' ? internals : null;
}

let testOverrideApi: NativeScene3DApi | null = null;
let cachedTauriApi: { readonly internals: TauriInternals; readonly api: NativeScene3DApi } | null = null;

const UNAVAILABLE_API: NativeScene3DApi = {
  available: false,
  info: () => Promise.reject(new Error('Native 3D renderer requires the Vibe CS desktop shell')),
  createViewport: () => Promise.resolve(),
  destroyViewport: () => Promise.resolve(),
  renderFrame: () => Promise.resolve(new ArrayBuffer(0)),
  loadMap: () => Promise.reject(new Error('Native 3D renderer requires the Vibe CS desktop shell')),
  unloadMap: () => Promise.resolve(),
  setFrame: () => Promise.resolve(),
  cameraInput: () => Promise.resolve(),
  setQuality: () => Promise.resolve(),
  pickPlayer: () => Promise.resolve(null),
};

/** Test-only injection seam for unit/interaction tests without a live Tauri window. */
export function setNativeScene3DApiForTests(api: NativeScene3DApi | null): void {
  testOverrideApi = api;
}

export function getNativeScene3DApi(): NativeScene3DApi {
  if (testOverrideApi !== null) return testOverrideApi;
  const internals = getTauriInternals();
  if (internals === null) {
    return UNAVAILABLE_API;
  }
  if (cachedTauriApi !== null && cachedTauriApi.internals === internals) {
    return cachedTauriApi.api;
  }
  const api: NativeScene3DApi = {
    available: true,
    info: () => internals.invoke<NativeRendererInfo>('scene3d_info'),
    createViewport: (viewportId) => internals.invoke<void>('scene3d_create_viewport', { viewportId }),
    destroyViewport: (viewportId) => internals.invoke<void>('scene3d_destroy_viewport', { viewportId }),
    renderFrame: (viewportId, width, height) =>
      internals.invoke<ArrayBuffer>('scene3d_render_frame', { viewportId, width, height }),
    loadMap: (mapName) => internals.invoke<number>('scene3d_load_map', { mapName }),
    unloadMap: () => internals.invoke<void>('scene3d_unload_map'),
    setFrame: (viewportId, snapshot) => internals.invoke<void>('scene3d_set_frame', { viewportId, snapshot }),
    cameraInput: (viewportId, input) => internals.invoke<void>('scene3d_camera_input', { viewportId, input }),
    setQuality: (viewportId, quality) => internals.invoke<void>('scene3d_set_quality', { viewportId, quality }),
    pickPlayer: (viewportId, u, v) => internals.invoke<string | null>('scene3d_pick_player', { viewportId, u, v }),
  };
  cachedTauriApi = { internals, api };
  return api;
}
