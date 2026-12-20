/** Typed Tauri IPC bridge to the offscreen native Rust Vulkan/DX12 wgpu 3D renderer. */

import { Channel, isTauri } from '@tauri-apps/api/core';

import type { FreeCameraKey } from './freeCamera';
import type { CameraPreview } from '../../shared/desktop/generated/CameraPreview';
import type { ReplayPose } from '../../shared/desktop/generated/ReplayPose';
import { createSnapshotElisionTracker } from './scene3dView/snapshotElision';
import type { Scene3DMode } from './types';

export type NativeQualityLevel = 'off' | 'medium' | 'high';
export type NativeShadowMode = 'sun' | 'all';
export type NativeMsaaSamples = 1 | 2 | 4;
export type NativeFsrMode =
  | 'off'
  | 'native-aa'
  | 'ultra-quality'
  | 'quality'
  | 'balanced'
  | 'performance';
export type NativeUpscalerMethod = 'dlss' | 'temporal' | 'spatial';
export type NativeFlashMode = 'observer' | 'inEye';

export interface NativeRendererInfo {
  readonly adapterName: string;
  readonly backend: string;
  readonly hasPipelineCache: boolean;
  readonly pipelineCompileMs: number;
  readonly loadedMap: string | null;
  readonly mapUploadMs: number | null;
  readonly fsr3Available?: boolean;
  readonly dlssAvailable?: boolean;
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
  readonly fsrMode: NativeFsrMode;
  readonly upscalerMethod: NativeUpscalerMethod;
}

export interface NativePaintState {
  readonly kit: number;
  readonly seed: number;
  readonly wear: number;
}

export interface NativeGloveState {
  readonly itemDef: number;
  readonly paint?: NativePaintState | null;
}

export interface NativeStickerState {
  readonly slot: number;
  readonly stickerId: number;
  readonly schemaSlot?: number;
  readonly wear?: number;
  readonly scale?: number;
  readonly rotation?: number;
  readonly offsetX?: number;
  readonly offsetY?: number;
}

export interface NativeCharmState {
  readonly charmId: number;
  readonly stickerId?: number;
  readonly seed?: number;
  readonly offset?: readonly [number, number, number] | null;
}

export interface NativeInventoryWeapon {
  readonly itemDef: number;
  readonly active?: boolean;
  readonly paint?: NativePaintState | null;
  readonly stickers?: readonly NativeStickerState[];
  readonly stattrak?: number | null;
  readonly nametag?: string | null;
  readonly charm?: NativeCharmState | null;
}

export interface NativePlayerState {
  readonly pose?: {
    readonly from: ReplayPose;
    readonly to: ReplayPose | null;
    readonly alpha: number;
    readonly elapsed: number;
  };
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
  readonly hasDefuser: boolean;
  readonly velocity?: readonly [number, number, number];
  readonly onGround?: boolean;
  readonly onLadder?: boolean;
  readonly eyeOffsetZ?: number | null;
  readonly aimPunch?: readonly [number, number];
  readonly viewPunch?: readonly [number, number, number];
  readonly zoomLevel?: number;
  readonly flashAlpha?: number;
  readonly flashMaxAlpha?: number;
  readonly flashDuration?: number;
  readonly flashRemaining?: number;
  readonly flashOnsetTick?: number | null;
  readonly leftHanded?: boolean;
  readonly viewmodelFov?: number | null;
  readonly viewmodelOffset?: readonly [number, number, number] | null;
  readonly weaponSwitchTick?: number | null;
  readonly weaponDrawAlt?: boolean;
  readonly weaponInspect?: readonly [number, number] | null;
  readonly stridePhase?: number | null;
  readonly reloading?: boolean;
  readonly firing?: boolean;
  /** Rounds left in the active clip (`m_iClip1`); selects `reload_empty` / `shoot_empty`. */
  readonly activeWeaponAmmo?: number | null;
  /** Entity handle of the currently held weapon (`m_hActiveWeapon`); disambiguates same-item switches. */
  readonly activeWeaponEntity?: number | null;
  /** Suppressor currently attached (`m_bSilencerOn` for M4A1-S / USP-S). */
  readonly silencerOn?: boolean | null;
  /** Grenade throw strength `[0, 1]` (`0` underhand, `0.5` mid, `1` overhand). */
  readonly throwStrength?: number | null;
  /** Bolt-action cycle pending (`m_bNeedsBoltAction` for AWP / SSG 08). */
  readonly needsBoltAction?: boolean;
  /** Secondary fire input held (knife heavy stab, R8 fan, silencer toggle). */
  readonly secondaryFire?: boolean;
  /** Grenade pin pulled (`m_bPinPulled`); drives the viewmodel `pullpin` -> `throw` sequence. */
  readonly pinPulled?: boolean;
  readonly planting?: boolean;
  readonly defusing?: boolean;
  readonly characterDef?: number | null;
  readonly meshGroupMask?: string | number | null;
  readonly glove?: NativeGloveState | null;
  readonly weaponItemDef?: number | null;
  readonly weaponPaint?: NativePaintState | null;
  readonly weaponStickers?: readonly NativeStickerState[];
  readonly weaponStattrak?: number | null;
  readonly weaponNametag?: string | null;
  readonly weaponCharm?: NativeCharmState | null;
  readonly inventory?: readonly NativeInventoryWeapon[];
}

export interface NativeUtilityState {
  readonly kind: string;
  readonly position: readonly [number, number, number];
  readonly radius: number;
  readonly alpha: number;
  readonly flying: boolean;
  readonly id?: string | null;
  readonly team?: string | null;
  readonly ageSec?: number;
  readonly durationSec?: number | null;
  readonly smokeField?: readonly number[] | null;
  readonly prevSmokeField?: readonly number[] | null;
  readonly smokeFieldMix?: number;
  readonly smokeClockSec?: number | null;
  readonly smokeColor?: readonly [number, number, number] | null;
  readonly fireCells?: readonly {
    readonly position: readonly [number, number, number];
    readonly birthSec: number;
  }[];
  readonly velocity?: readonly [number, number, number] | null;
}

export interface NativeTracerState {
  readonly start: readonly [number, number, number];
  readonly end: readonly [number, number, number];
  readonly alpha: number;
  readonly ageSec?: number | null;
  readonly playerId?: string | null;
  readonly weaponItemDef?: number | null;
  readonly silenced?: boolean;
  readonly shotIndex?: number | null;
}

export interface NativeBombState {
  readonly position: readonly [number, number, number];
  readonly phase: string;
  readonly plantedAtTick?: number | null;
  readonly explodeAtTick?: number | null;
  readonly holderId?: string | null;
}

export type NativeCombatEvent =
  | {
    readonly kind: 'fire';
    readonly tick: number;
    readonly playerId: string;
    readonly weapon?: string | null;
    readonly weaponItemDef?: number | null;
    readonly silenced?: boolean;
  }
  | {
    readonly kind: 'impact';
    readonly tick: number;
    readonly start: readonly [number, number, number];
    readonly end: readonly [number, number, number];
  }
  | {
    readonly kind: 'hurt';
    readonly tick: number;
    readonly victimId: string;
    readonly attackerId?: string | null;
    readonly damage?: number;
    readonly hitgroup?: number;
    readonly headshot?: boolean;
    readonly armorDamage?: number;
    readonly hitPose?: {
      readonly victimPosition: readonly [number, number, number];
      readonly victimDuck: number;
      readonly victimYaw: number;
      readonly attackerPosition: readonly [number, number, number] | null;
      readonly attackerDuck: number;
      readonly attackerEyeZ: number | null;
    } | null;
  }
  | {
    readonly kind: 'kill';
    readonly tick: number;
    readonly victimId: string;
    readonly attackerId?: string | null;
    readonly weapon?: string | null;
    readonly weaponItemDef?: number | null;
    readonly headshot?: boolean;
    readonly hitgroup?: number | null;
    readonly victimPosition?: readonly [number, number, number] | null;
    readonly attackerPosition?: readonly [number, number, number] | null;
    readonly ragdollVelocity?: readonly [number, number, number] | null;
    readonly ragdollForce?: readonly [number, number, number] | null;
    readonly forceIsDirection?: boolean;
    readonly deathYaw?: number | null;
    readonly forceBone?: number | null;
    readonly ragdollOrigin?: readonly [number, number, number] | null;
    readonly impactPosition?: readonly [number, number, number] | null;
  }
  | {
    readonly kind: 'grenadeDetonate';
    readonly tick: number;
    readonly grenade: string;
    readonly position: readonly [number, number, number];
    readonly team?: string | null;
    readonly extinguishedTick?: number | null;
  }
  | {
    readonly kind: 'breakable';
    readonly tick: number;
    readonly entityIndex: number;
    readonly position: readonly [number, number, number];
    readonly halfExtents?: readonly [number, number, number] | null;
  }
  | {
    readonly kind: 'bomb';
    readonly tick: number;
    readonly event: 'planted' | 'exploded' | 'defused';
    readonly position: readonly [number, number, number];
  };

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
  readonly serverTimeSec?: number | null;
  readonly roundNumber?: number | null;
  readonly flashMode?: NativeFlashMode;
  readonly mode: Scene3DMode | null;
  readonly selectedPlayerId: string | null;
  readonly showPlayers: boolean;
  readonly showUtilities: boolean;
  readonly showBomb: boolean;
  readonly cutaway: boolean;
  readonly cameraAspectRatio: number | null;
  readonly shot?: ReplayShot | null;
  readonly cameraPose: NativeCameraSample | null;
  readonly cameraPath: readonly NativeCameraSample[];
  readonly players: readonly NativePlayerState[];
  readonly utilities: readonly NativeUtilityState[];
  readonly tracers: readonly NativeTracerState[];
  readonly bomb: NativeBombState | null;
  readonly dynamicProps: readonly NativePropState[];
  readonly events?: readonly NativeCombatEvent[];
  readonly roundDecalEvents?: readonly NativeCombatEvent[];
  /** Suffix for the current round, in tick order. Mutually exclusive with roundDecalEvents. */
  readonly roundDecalAppend?: readonly NativeCombatEvent[];
  /** Count the receiver must already hold before applying roundDecalAppend. */
  readonly roundDecalBaseCount?: number;
  /** Revision of the complete history after replacing or appending events. */
  readonly roundDecalRevision?: number;
}

export type NativeCameraInput =
  | { readonly kind: 'orbit'; readonly dx: number; readonly dy: number }
  | { readonly kind: 'pan'; readonly dx: number; readonly dy: number }
  | { readonly kind: 'zoom'; readonly delta: number }
  | { readonly kind: 'move'; readonly forward: number; readonly right: number; readonly up: number; readonly dt: number }
  | { readonly kind: 'setMode'; readonly mode: Scene3DMode }
  | { readonly kind: 'reset' };

export type ReplaySourceRef =
  | { readonly kind: 'demo'; readonly demoId: string }
  | { readonly kind: 'run'; readonly runId: string };

export interface NativeReplaySupplements {
  readonly rounds?: readonly { readonly startTick: number; readonly endTick: number }[];
  readonly cameraSamples?: readonly NativeCameraSample[];

}

export interface NativeReplayLoadedInfo {
  readonly startTick: number;
  readonly endTick: number;
  readonly tickRate: number;
  readonly frameCount: number;
}

export interface ReplayShot {
  readonly pov: CameraPreview['pov'];
  readonly startTick: number;
  readonly fps: number;
}

export interface NativeReplayPlaybackControl {
  readonly tick: number;
  readonly playing: boolean;
  readonly rate: number;
  readonly seekRevision: number;
  readonly view: {
    readonly mode: Scene3DMode;
    readonly selectedPlayerId?: string;
    /** Visible layer mask. Players = 1, utilities = 2, bomb = 4. Omit when all are visible. */
    readonly layers?: number;
    readonly cutaway?: true;
    readonly cameraAspectRatio?: number;
    readonly shot?: ReplayShot;
    readonly livePose?: FreeCameraKey;
  };
}

export interface NativeScene3DApi {
  readonly available: boolean;
  readonly info: () => Promise<NativeRendererInfo>;
  readonly createViewport: (viewportId: string, onReady: () => void) => Promise<void>;
  readonly destroyViewport: (viewportId: string) => Promise<void>;
  readonly syncSurface?: (
    viewportId: string,
    x: number,
    y: number,
    width: number,
    height: number,
    visible: boolean,
    occluders: readonly (readonly [number, number, number, number])[],
  ) => Promise<boolean>;
  readonly presentFrame?: (
    viewportId: string,
    width: number,
    height: number,
    snapshot?: NativeSceneFrameSnapshot,
  ) => Promise<void>;
  readonly renderFrame: (
    viewportId: string,
    width: number,
    height: number,
    snapshot?: NativeSceneFrameSnapshot,
  ) => Promise<ArrayBuffer>;
  readonly loadMap: (mapName: string) => Promise<number>;
  readonly unloadMap: () => Promise<void>;
  readonly loadReplay?: (viewportId: string, source: ReplaySourceRef, supplements: NativeReplaySupplements) => Promise<NativeReplayLoadedInfo>;
  readonly setReplayControl?: (viewportId: string, control: NativeReplayPlaybackControl, width?: number, height?: number) => Promise<FreeCameraKey | null>;
  readonly unloadReplay?: (viewportId: string) => Promise<void>;
  readonly cameraInput: (viewportId: string, input: NativeCameraInput) => Promise<void>;
  readonly setQuality: (viewportId: string, quality: NativeRenderQuality) => Promise<void>;
  readonly pickPlayer: (viewportId: string, u: number, v: number) => Promise<string | null>;
}

interface TauriInternals {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}

function getTauriInternals(): TauriInternals | null {
  // The browser dev bridge also installs invoke, but has no native renderer.
  if (typeof window === 'undefined' || !isTauri()) return null;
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
  // Enable append dispatch when the native host applies suffixes at ordered snapshot ingestion.
  const tracker = createSnapshotElisionTracker();
  const tauri = internals;
  function prepareAndDispatch<T>(
    cmd: 'scene3d_render_frame' | 'scene3d_present_frame',
    viewportId: string,
    width: number,
    height: number,
    snapshot?: NativeSceneFrameSnapshot,
  ): Promise<T> {
    if (snapshot === undefined) {
      return tauri.invoke<T>(cmd, { viewportId, width, height });
    }
    return tracker.elideAndTrack(viewportId, snapshot, (payload) =>
      tauri.invoke<T>(cmd, { viewportId, width, height, snapshot: payload }),
    );
  }

  const api: NativeScene3DApi = {
    available: true,
    info: () => tauri.invoke<NativeRendererInfo>('scene3d_info'),
    createViewport: (viewportId, onReady) => {
      tracker.resetViewport(viewportId);
      const onModelsReady = new Channel<void>(onReady);
      return tauri.invoke<void>('scene3d_create_viewport', { viewportId, onModelsReady });
    },
    destroyViewport: (viewportId) => {
      tracker.resetViewport(viewportId);
      return tauri.invoke<void>('scene3d_destroy_viewport', { viewportId });
    },
    syncSurface: (viewportId, x, y, width, height, visible, occluders) =>
      tauri.invoke<boolean>('scene3d_sync_surface', {
        viewportId,
        x,
        y,
        width,
        height,
        visible,
        occluders,
      }),
    presentFrame: (viewportId, width, height, snapshot) =>
      prepareAndDispatch<void>('scene3d_present_frame', viewportId, width, height, snapshot),
    renderFrame: (viewportId, width, height, snapshot) =>
      prepareAndDispatch<ArrayBuffer>('scene3d_render_frame', viewportId, width, height, snapshot),
    loadMap: (mapName) => {
      tracker.resetAll();
      return tauri.invoke<number>('scene3d_load_map', { mapName });
    },
    unloadMap: () => {
      tracker.resetAll();
      return tauri.invoke<void>('scene3d_unload_map');
    },
    loadReplay: (viewportId, source, supplements) =>
      tauri.invoke<NativeReplayLoadedInfo>('scene3d_load_replay', { viewportId, source, supplements }),
    setReplayControl: (viewportId, control, width, height) =>
      tauri.invoke<FreeCameraKey | null>('scene3d_set_replay_control', { viewportId, control, width, height }),
    unloadReplay: (viewportId) => tauri.invoke<void>('scene3d_unload_replay', { viewportId }),
    cameraInput: (viewportId, input) => tauri.invoke<void>('scene3d_camera_input', { viewportId, input }),
    setQuality: (viewportId, quality) => tauri.invoke<void>('scene3d_set_quality', { viewportId, quality }),
    pickPlayer: (viewportId, u, v) => tauri.invoke<string | null>('scene3d_pick_player', { viewportId, u, v }),
  };
  cachedTauriApi = { internals, api };
  return api;
}
