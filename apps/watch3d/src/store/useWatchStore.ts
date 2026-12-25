import { create } from 'zustand';
import type { FloorMode, MapFloor } from '../renderer/floors';
import { DEFAULT_QUALITY } from '../renderer/quality.ts';
import { roofView, type RoofMode } from '../renderer/roofMode.ts';
import {
  CSTV_SOURCE_PRESETS,
  INITIAL_MATCH_SCORE,
  type CameraPreset,
  type CstvSourcePreset,
  type MapLoadProgress,
  type MatchScore,
  type RenderQuality,
  type SandboxFrame,
} from '../types/sandbox.ts';

interface DemoTimelineState {
  startSec: number;
  endSec: number;
  currentSec: number;
  isLive: boolean;
}

interface WatchStoreState {
  roomId: string;
  cstvPreset: CstvSourcePreset;
  cstvUrl: string;
  selectedMapId: string;
  cameraPreset: CameraPreset | null;
  directorEnabled: boolean;
  directorStatus: string | null;
  renderQuality: RenderQuality;
  roofMode: RoofMode;
  revealLower: boolean;
  floors: MapFloor[];
  floorMode: FloorMode;
  activeFloor: number | null;
  showLabels: boolean;
  showSightlines: boolean;
  videoDelaySec: number;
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
  localDemoFile: File | null;
  localVideoFile: File | null;

  setRoomId: (roomId: string) => void;
  setCstvPreset: (preset: CstvSourcePreset) => void;
  setCstvUrl: (url: string) => void;
  setSelectedMapId: (mapId: string) => void;
  setCameraPreset: (preset: CameraPreset | null) => void;
  setDirectorEnabled: (enabled: boolean) => void;
  setRenderQuality: (quality: RenderQuality) => void;
  setRoofMode: (mode: RoofMode) => void;
  toggleRoofCut: () => void;
  toggleRevealLower: () => void;
  setFloors: (floors: MapFloor[]) => void;
  setFloorMode: (mode: FloorMode) => void;
  setActiveFloor: (activeFloor: number | null) => void;
  toggleLabels: () => void;
  toggleSightlines: () => void;
  setVideoDelaySec: (delaySec: number) => void;
  nudgeVideoDelay: (deltaSec: number) => void;
  toggleSyncLock: () => void;
  setIsPlaying: (playing: boolean) => void;
  togglePlaying: () => void;
  setVolume: (volume: number) => void;
  toggleMuted: () => void;
  setBridgeStatus: (connected: boolean, version?: string | null) => void;
  setCurrentFrame: (frame: SandboxFrame | null) => void;
  setStatusMessage: (message: string) => void;
  setErrorMessage: (message: string | null) => void;
  setMapLoadProgress: (progress: MapLoadProgress | null) => void;
  setDemoTimeline: (timeline: DemoTimelineState | null) => void;
  setLocalDemoFile: (file: File | null) => void;
  setLocalVideoFile: (file: File | null) => void;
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

export const useWatchStore = create<WatchStoreState>((set, get) => ({
  roomId: '6657',
  cstvPreset: 'singapore-a',
  cstvUrl: CSTV_SOURCE_PRESETS['singapore-a'].url,
  selectedMapId: 'de_mirage',
  cameraPreset: null,
  directorEnabled: false,
  directorStatus: null,
  renderQuality: DEFAULT_QUALITY,
  roofMode: 'auto',
  revealLower: false,
  floors: [],
  floorMode: 'auto',
  activeFloor: null,
  showLabels: true,
  showSightlines: true,
  videoDelaySec: 12,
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
  localDemoFile: null,
  localVideoFile: null,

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
    set(state => state.selectedMapId === selectedMapId ? state : {
      selectedMapId,
      floors: [],
      floorMode: 'auto',
      activeFloor: null,
      revealLower: false,
    }),

  setCameraPreset: (cameraPreset) =>
    set({
      cameraPreset,
      directorEnabled: false,
      directorStatus: null,
    }),

  setDirectorEnabled: (directorEnabled) =>
    set((state) => ({
      directorEnabled,
      directorStatus: directorStatus(directorEnabled, state.currentFrame),
      cameraPreset: directorEnabled ? null : state.cameraPreset,
      floorMode: directorEnabled ? 'auto' : state.floorMode,
    })),

  setRoofMode: roofMode => set(roofMode === 'closed' ? { roofMode, revealLower: false } : { roofMode }),
  toggleRoofCut: () => {
    const { roofMode, floorMode, directorEnabled, revealLower, setRoofMode } = get();
    setRoofMode(roofView(roofMode, floorMode, directorEnabled, revealLower).cut ? 'closed' : 'cut');
  },
  toggleRevealLower: () => set(state => ({ revealLower: !state.revealLower })),
  setFloors: floors => set({ floors }),
  setFloorMode: floorMode => set(typeof floorMode === 'number'
    ? { floorMode, directorEnabled: false, directorStatus: null } : { floorMode }),
  setActiveFloor: activeFloor => set({ activeFloor }),
  toggleLabels: () => set((state) => ({ showLabels: !state.showLabels })),
  toggleSightlines: () => set((state) => ({ showSightlines: !state.showSightlines })),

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
}));
