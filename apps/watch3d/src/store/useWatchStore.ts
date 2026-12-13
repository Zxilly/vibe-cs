import { create } from 'zustand';
import {
  ACTIVE_DUTY_MAPS,
  CSTV_SOURCE_PRESETS,
  INITIAL_MATCH_SCORE,
  type CameraPreset,
  type CstvSourcePreset,
  type MapLoadProgress,
  type MatchScore,
  type RenderQuality,
  type SandboxFrame,
} from '../types/sandbox';

export interface DemoTimelineState {
  startSec: number;
  endSec: number;
  currentSec: number;
  isLive: boolean;
}

export interface WatchStoreState {
  roomId: string;
  cstvPreset: CstvSourcePreset;
  cstvUrl: string;
  selectedMapId: string;
  cameraPreset: CameraPreset;
  directorEnabled: boolean;
  directorStatus: string | null;
  renderQuality: RenderQuality;
  roofCutEnabled: boolean;
  roofCutZ: number;
  showLabels: boolean;
  showSightlines: boolean;
  videoDelaySec: number;
  syncOffsetMs: number;
  syncLocked: boolean;
  isPlaying: boolean;
  volume: number;
  isMuted: boolean;
  bridgeConnected: boolean;
  bridgeVersion: string | null;
  matchScore: MatchScore;
  currentFrame: SandboxFrame | null;
  statusMessage: string;
  errorMessage: string | null;
  mapLoadProgress: MapLoadProgress | null;
  demoTimeline: DemoTimelineState | null;
  seekTargetSec: number | null;
  seekNonce: number;
  localDemoFile: File | null;
  localVideoFile: File | null;
  cameraPresetNonce: number;
  cameraResetNonce: number;
  connectNonce: number;

  setRoomId: (roomId: string) => void;
  setCstvPreset: (preset: CstvSourcePreset) => void;
  setCstvUrl: (url: string) => void;
  setSelectedMapId: (mapId: string) => void;
  setCameraPreset: (preset: CameraPreset) => void;
  setDirectorEnabled: (enabled: boolean) => void;
  setRenderQuality: (quality: RenderQuality) => void;
  setRoofCutEnabled: (enabled: boolean) => void;
  toggleRoofCut: () => void;
  setRoofCutZ: (z: number) => void;
  toggleLabels: () => void;
  toggleSightlines: () => void;
  setVideoDelaySec: (delaySec: number) => void;
  nudgeVideoDelay: (deltaSec: number) => void;
  setSyncOffsetMs: (offsetMs: number) => void;
  toggleSyncLock: () => void;
  setIsPlaying: (playing: boolean) => void;
  togglePlaying: () => void;
  setVolume: (volume: number) => void;
  toggleMuted: () => void;
  setBridgeStatus: (connected: boolean, version?: string | null) => void;
  setMatchScore: (score: MatchScore) => void;
  setCurrentFrame: (frame: SandboxFrame | null) => void;
  setStatusMessage: (message: string) => void;
  setErrorMessage: (message: string | null) => void;
  setMapLoadProgress: (progress: MapLoadProgress | null) => void;
  setDemoTimeline: (timeline: DemoTimelineState | null) => void;
  requestDemoSeek: (matchTimeSec: number) => void;
  setLocalDemoFile: (file: File | null) => void;
  setLocalVideoFile: (file: File | null) => void;
  requestCameraReset: () => void;
  requestConnect: () => void;
}

const MIN_VIDEO_DELAY_SEC = 0;
const MAX_VIDEO_DELAY_SEC = 180;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function directorStatus(enabled: boolean, frame: SandboxFrame | null) {
  if (!enabled) return null;
  return frame?.observer ? `OB: ${frame.observer.name}` : '智能导播';
}

function defaultRoofZForMap(mapId: string): number {
  return ACTIVE_DUTY_MAPS.find((m) => m.id === mapId)?.defaultRoofCutZ ?? 280;
}

export const useWatchStore = create<WatchStoreState>((set) => ({
  roomId: '6657',
  cstvPreset: 'singapore-a',
  cstvUrl: CSTV_SOURCE_PRESETS['singapore-a'].url,
  selectedMapId: 'de_mirage',
  cameraPreset: 'sandbox',
  directorEnabled: false,
  directorStatus: null,
  renderQuality: 'medium',
  roofCutEnabled: true,
  roofCutZ: defaultRoofZForMap('de_mirage'),
  showLabels: true,
  showSightlines: true,
  videoDelaySec: 12,
  syncOffsetMs: 0,
  syncLocked: true,
  isPlaying: true,
  volume: 0.75,
  isMuted: false,
  bridgeConnected: false,
  bridgeVersion: null,
  matchScore: INITIAL_MATCH_SCORE,
  currentFrame: null,
  statusMessage: '就绪 — 选择直播间或 CSTV 源开始 3D 沙盒观赛',
  errorMessage: null,
  mapLoadProgress: null,
  demoTimeline: null,
  seekTargetSec: null,
  seekNonce: 0,
  localDemoFile: null,
  localVideoFile: null,
  cameraPresetNonce: 0,
  cameraResetNonce: 0,
  connectNonce: 0,

  setRoomId: (roomId) => set({ roomId }),
  setRenderQuality: (renderQuality) => set({ renderQuality }),

  setCstvPreset: (preset) =>
    set((state) => {
      if (preset === 'singapore-a' || preset === 'singapore-b') {
        return {
          cstvPreset: preset,
          cstvUrl: CSTV_SOURCE_PRESETS[preset].url,
          errorMessage: null,
        };
      }
      return {
        cstvPreset: preset,
        cstvUrl: preset === 'custom' ? state.cstvUrl : '',
        errorMessage: null,
      };
    }),

  setCstvUrl: (cstvUrl) => set({ cstvUrl }),

  setSelectedMapId: (selectedMapId) =>
    set({
      selectedMapId,
      roofCutZ: defaultRoofZForMap(selectedMapId),
    }),

  setCameraPreset: (cameraPreset) =>
    set((state) => ({
      cameraPreset,
      directorEnabled: false,
      directorStatus: null,
      cameraPresetNonce: state.cameraPresetNonce + 1,
    })),

  setDirectorEnabled: (directorEnabled) => set(state => ({
    directorEnabled,
    directorStatus: directorStatus(directorEnabled, state.currentFrame),
    cameraPresetNonce: 0,
  })),

  setRoofCutEnabled: (roofCutEnabled) => set({ roofCutEnabled }),

  toggleRoofCut: () =>
    set((state) => ({ roofCutEnabled: !state.roofCutEnabled })),

  setRoofCutZ: (roofCutZ) => set({ roofCutZ }),

  toggleLabels: () => set((state) => ({ showLabels: !state.showLabels })),

  toggleSightlines: () =>
    set((state) => ({ showSightlines: !state.showSightlines })),

  setVideoDelaySec: (delaySec) =>
    set({
      videoDelaySec: clamp(Math.round(delaySec * 10) / 10, MIN_VIDEO_DELAY_SEC, MAX_VIDEO_DELAY_SEC),
    }),

  nudgeVideoDelay: (deltaSec) =>
    set((state) => ({
      videoDelaySec: clamp(
        Math.round((state.videoDelaySec + deltaSec) * 10) / 10,
        MIN_VIDEO_DELAY_SEC,
        MAX_VIDEO_DELAY_SEC,
      ),
    })),

  setSyncOffsetMs: (syncOffsetMs) => set({ syncOffsetMs }),

  toggleSyncLock: () => set((state) => ({ syncLocked: !state.syncLocked })),

  setIsPlaying: (isPlaying) => set({ isPlaying }),

  togglePlaying: () => set((state) => ({ isPlaying: !state.isPlaying })),

  setVolume: (volume) =>
    set({
      volume: clamp(volume, 0, 1),
      isMuted: volume <= 0,
    }),

  toggleMuted: () => set((state) => ({ isMuted: !state.isMuted })),

  setBridgeStatus: (bridgeConnected, bridgeVersion = null) =>
    set({ bridgeConnected, bridgeVersion }),

  setMatchScore: (matchScore) => set({ matchScore }),

  setCurrentFrame: (currentFrame) =>
    set((state) => ({
      currentFrame,
      directorStatus: directorStatus(state.directorEnabled, currentFrame),
      matchScore: currentFrame ? currentFrame.score : state.matchScore,
    })),

  setStatusMessage: (statusMessage) => set({ statusMessage }),

  setErrorMessage: (errorMessage) => set({ errorMessage }),

  setMapLoadProgress: (mapLoadProgress) => set({ mapLoadProgress }),

  setDemoTimeline: (demoTimeline) => set({ demoTimeline }),

  requestDemoSeek: (seekTargetSec) =>
    set((state) => ({
      seekTargetSec,
      seekNonce: state.seekNonce + 1,
      demoTimeline: state.demoTimeline
        ? { ...state.demoTimeline, currentSec: seekTargetSec }
        : state.demoTimeline,
    })),

  setLocalDemoFile: (localDemoFile) =>
    set({
      localDemoFile,
      statusMessage: localDemoFile
        ? `已选择本地 Demo: ${localDemoFile.name}`
        : '已清除本地 Demo',
    }),

  setLocalVideoFile: (localVideoFile) =>
    set({
      localVideoFile,
      statusMessage: localVideoFile
        ? `已选择本地视频: ${localVideoFile.name}`
        : '已清除本地视频',
    }),

  requestCameraReset: () =>
    set((state) => ({ cameraResetNonce: state.cameraResetNonce + 1, cameraPresetNonce: 0,
      directorEnabled: false, directorStatus: null })),

  requestConnect: () =>
    set((state) => ({
      connectNonce: state.connectNonce + 1,
      errorMessage: null,
    })),
}));
