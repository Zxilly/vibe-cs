import { create } from 'zustand';
import type { DemoRound } from '../cstv/demoRounds';
import type { OnlineSource } from '../player/online.ts';
import type { PageSource } from '../player/platform.ts';
import type { FloorMode, MapFloor } from '../renderer/floors';
import { DEFAULT_QUALITY } from '../renderer/quality.ts';
import { DEFAULT_CUT_HEIGHT } from '../renderer/cutHeight.ts';
import { roofView, type RoofMode } from '../renderer/roofMode.ts';
import {
  INITIAL_MATCH_SCORE,
  type CameraPreset,
  type MapLoadProgress,
  type MatchScore,
  type RenderQuality,
  type SandboxFrame,
  type WeaponView,
} from '../types/sandbox.ts';

interface DemoTimelineState {
  startSec: number;
  originSec: number;
  endSec: number;
  currentSec: number;
  isLive: boolean;
  durationSec?: number;
  pendingSec?: number;
  rounds?: DemoRound[];
}

export type VideoLayout = 'split' | 'pip' | 'focus' | 'studio';

export type VideoSource =
  | { kind: 'online'; source: OnlineSource }
  | { kind: 'host'; source: PageSource }
  | { kind: 'douyu'; roomId: string }
  | { kind: 'local'; file: File };

export interface Sources {
  data: string | File | null;
  video: VideoSource | null;
  auto: boolean;
}

interface WatchStoreState {
  sources: Sources;
  layout: VideoLayout;
  setLayout: (layout: VideoLayout) => void;
  clockReady: boolean;
  offsetSec: number;
  selectedMapId: string;
  cameraPreset: CameraPreset | null;
  directorEnabled: boolean;
  renderQuality: RenderQuality;
  roofMode: RoofMode;
  cutHeight: number;
  selectedPlayerId: string | null;
  povId: string | null;
  showInputs: boolean;
  weaponView: WeaponView;
  playbackRate: number;
  showTrails: boolean;
  showUtility: boolean;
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
  connect: (sources: Sources, offset?: number) => void;
  setClockReady: (ready: boolean) => void;
  setOffsetSec: (seconds: number) => void;
  setSelectedMapId: (mapId: string) => void;
  setCameraPreset: (preset: CameraPreset | null) => void;
  setDirectorEnabled: (enabled: boolean) => void;
  setRenderQuality: (quality: RenderQuality) => void;
  setRoofMode: (mode: RoofMode) => void;
  setCutHeight: (meters: number) => void;
  selectPlayer: (id: string | null) => void;
  setPov: (id: string | null) => void;
  togglePov: () => void;
  toggleInputs: () => void;
  setWeaponView: (view: WeaponView) => void;
  setPlaybackRate: (rate: number) => void;
  toggleTrails: () => void;
  toggleUtility: () => void;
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
}

const MIN_VIDEO_DELAY_SEC = 0;
const MAX_VIDEO_DELAY_SEC = 180;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

export const useWatchStore = create<WatchStoreState>((set, get) => ({
  sources: { data: null, video: null, auto: false },
  layout: 'split',
  setLayout: layout => set({ layout }),
  clockReady: false,
  offsetSec: 0,
  selectedMapId: 'de_mirage',
  cameraPreset: 'sandbox',
  directorEnabled: false,
  renderQuality: DEFAULT_QUALITY,
  roofMode: 'cut',
  cutHeight: DEFAULT_CUT_HEIGHT,
  selectedPlayerId: null,
  povId: null,
  showInputs: true,
  weaponView: 'player',
  playbackRate: 1,
  showTrails: true,
  showUtility: true,
  revealLower: false,
  floors: [],
  floorMode: 'auto',
  activeFloor: null,
  showLabels: false,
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
  statusMessage: '',
  errorMessage: null,
  mapLoadProgress: null,
  demoTimeline: null,
  connect: (sources, offsetSec = sources.video?.kind === 'online' || sources.video?.kind === 'host'
    ? sources.video.source.startSec : 0) =>
    set(state => ({
      sources, offsetSec, statusMessage: '', errorMessage: null,
      ...(sources.data !== state.sources.data && {
        selectedPlayerId: null, povId: null, playbackRate: 1,
        cameraPreset: state.povId ? 'sandbox' as const : state.cameraPreset,
      }),
      layout: !sources.video || sources.video.kind === 'host'
        || (state.layout === 'studio' && sources.video.kind === 'online') ? 'split' : state.layout,
    })),
  setClockReady: clockReady => set({ clockReady }),
  setOffsetSec: offsetSec => set({ offsetSec }),
  setRenderQuality: (renderQuality) => set({ renderQuality }),

  setSelectedMapId: (selectedMapId) =>
    set(state => state.selectedMapId === selectedMapId ? state : {
      selectedMapId,
      selectedPlayerId: null,
      povId: null,
      cameraPreset: state.povId ? 'sandbox' : state.cameraPreset,
      floors: [],
      floorMode: 'auto',
      activeFloor: null,
      revealLower: false,
    }),

  setCameraPreset: (cameraPreset) =>
    set({
      cameraPreset,
      povId: null,
      directorEnabled: false,
    }),

  setDirectorEnabled: (directorEnabled) =>
    set((state) => ({
      directorEnabled,
      povId: directorEnabled ? null : state.povId,
      cameraPreset: directorEnabled ? null : state.cameraPreset,
      floorMode: directorEnabled ? 'auto' : state.floorMode,
    })),

  setRoofMode: roofMode => set(roofMode === 'closed' ? { roofMode, revealLower: false } : { roofMode }),
  setCutHeight: cutHeight => set({ cutHeight, roofMode: 'cut' }),
  selectPlayer: selectedPlayerId => set(state => ({
    selectedPlayerId, showTrails: !!selectedPlayerId || state.showTrails,
    povId: state.povId ? selectedPlayerId : null,
    cameraPreset: state.povId && !selectedPlayerId ? 'sandbox' : state.cameraPreset,
  })),
  setPov: povId => set(state => povId ? {
    povId, selectedPlayerId: povId, cameraPreset: null, directorEnabled: false, floorMode: 'all',
  } : state.povId ? { povId, cameraPreset: 'sandbox' } : state),
  togglePov: () => {
    const { currentFrame, selectedPlayerId, setPov, povId } = get();
    if (povId) return setPov(null);
    const players = currentFrame?.players;
    const player = players?.find(p => p.id === selectedPlayerId)
      ?? players?.find(p => p.alive && p.id === currentFrame?.observer?.targetPlayerId)
      ?? players?.find(p => p.alive);
    if (player) setPov(player.id);
  },
  toggleInputs: () => set(state => ({ showInputs: !state.showInputs })),
  setWeaponView: weaponView => set({ weaponView }),
  setPlaybackRate: playbackRate => set({ playbackRate }),
  toggleTrails: () => set(state => ({ showTrails: !state.showTrails })),
  toggleUtility: () => set(state => ({ showUtility: !state.showUtility })),
  toggleRoofCut: () => {
    const { roofMode, floorMode, directorEnabled, revealLower, setRoofMode } = get();
    setRoofMode(roofView(roofMode, floorMode, directorEnabled, revealLower).cut ? 'closed' : 'cut');
  },
  toggleRevealLower: () => set(state => ({ revealLower: !state.revealLower })),
  setFloors: floors => set({ floors }),
  setFloorMode: floorMode => set(state => typeof floorMode === 'number'
    ? { floorMode, directorEnabled: false, povId: null, cameraPreset: state.povId ? 'sandbox' : state.cameraPreset }
    : { floorMode }),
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
    set({
      currentFrame,
      matchScore: currentFrame ? currentFrame.score : INITIAL_MATCH_SCORE,
    }),

  setStatusMessage: (statusMessage) => set({ statusMessage }),
  setErrorMessage: (errorMessage) => set({ errorMessage }),
  setMapLoadProgress: (mapLoadProgress) => set({ mapLoadProgress }),
  setDemoTimeline: (demoTimeline) => set({ demoTimeline }),
}));
