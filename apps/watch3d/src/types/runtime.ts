import type { CameraPreset, MapLoadProgress, RenderQuality, SandboxFrame } from './sandbox';

/**
 * Clean wiring contract between the Watch3D UI shell and the downstream
 * Three.js renderer (`src/renderer/**`) and CSTV/player/sync modules
 * (`src/cstv/**`, `src/player/**`, `src/sync/**`).
 */
export interface Watch3DRendererHandle {
  setVideoElement(video: HTMLVideoElement | null): void;
  setMap(mapId: string): Promise<void> | void;
  setQuality(quality: RenderQuality): void;
  setCameraPreset(preset: CameraPreset): void;
  setDirectorMode(enabled: boolean): void;
  readonly isXRSupported: boolean;
  readonly isXRPresenting: boolean;
  enterXR(): Promise<void>;
  exitXR(): Promise<void>;
  resetCamera(): void;
  setRoofCut(enabled: boolean, z: number): void;
  setTacticalVisibility(opts: { showLabels: boolean; showSightlines: boolean }): void;
  pushFrame(frame: SandboxFrame | null): void;
  dispose(): void;
}

export interface Watch3DStreamControllerHandle {
  update(nowMs: number): void;
  connectDouyu(roomId: string): Promise<void>;
  connectCstv(url: string): Promise<void>;
  loadLocalDemo(file: File): Promise<void>;
  loadLocalVideo(file: File): Promise<void>;
  setPlaying(playing: boolean): void;
  setVolume(volume: number, muted: boolean): void;
  setVideoDelaySec(delaySec: number): void;
  setSyncOffsetMs(offsetMs: number): void;
  setSyncLocked(locked: boolean): void;
  seekDemo(matchTimeSec: number): void;
  dispose(): void;
}

export interface RendererEvents {
  onFrame(nowMs: number): void;
  onManualCamera(): void;
  onXRChange(supported: boolean, presenting: boolean): void;
  onMapLoadProgress?: (progress: MapLoadProgress | null) => void;
}

export interface Watch3DRuntimeFactory {
  mountRenderer?: (
    container: HTMLElement,
    videoElement: HTMLVideoElement,
    events: RendererEvents,
  ) => Watch3DRendererHandle;
  createStreamController?: (
    videoElement: HTMLVideoElement,
    onSandboxFrame?: (frame: SandboxFrame | null) => void,
  ) => Watch3DStreamControllerHandle;
}
