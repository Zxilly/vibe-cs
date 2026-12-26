import { useCallback, useEffect, useRef, useState } from 'react';
import { ControlDock } from './components/ControlDock';
import { playerForNumber } from './cstv/lineup';
import { Radar } from './components/Radar';
import type { RadarSurface } from './cstv/radar';
import { PlayerHud } from './components/PlayerHud';
import { InputHud } from './components/InputHud';
import { AnalysisTools } from './components/AnalysisTools';
import { CutHeight } from './components/CutHeight';
import { FloorPicker } from './components/FloorPicker';
import { Broadcast } from './components/Broadcast';
import type { EmbedClock } from './player/EmbedClock';
import { PANEL_HASH } from './player/platform';
import { listenToWatchPage } from './player/watchPage';
import { TopBar } from './components/TopBar';
import { ViewportStage } from './components/ViewportStage';
import { ArenaScene } from './renderer/ArenaScene';
import { RigSelection } from './renderer/viewmodel/RigSelection';
import { useWatchStore } from './store/useWatchStore';
import { createWatch3DStreamController } from './sync/StreamController';
import { getWatch3DBridge } from './types/bridge';
import { CSTV_SOURCE_PRESETS, type CameraPreset } from './types/sandbox';

type StreamController = ReturnType<typeof createWatch3DStreamController>;
const hosted = window.parent !== window && window.parent === window.top && location.hash === PANEL_HASH;

export function App() {
  const canvasContainerRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  const rendererRef = useRef<ArenaScene | null>(null);
  const streamRef = useRef<StreamController | null>(null);
  const autoConnectedRef = useRef(false);
  const [timeline, setTimeline] = useState<StreamController['timeline'] | null>(null);
  const [rigs] = useState(() => new RigSelection());
  const [xr, setXR] = useState({ supported: false, presenting: false });
  const [xrPending, setXRPending] = useState(false);
  const [clean, setClean] = useState(false);
  const [radar, setRadar] = useState<RadarSurface>();
  const toggleClean = useCallback(() => setClean(value => !value), []);
  const videoSource = useWatchStore(s => s.sources.video);
  const layout = useWatchStore(s => s.layout);
  const pov = useWatchStore(s => !!s.povId);
  const hasVideo = videoSource && videoSource.kind !== 'host';
  const view = hasVideo ? layout : 'map';
  const cleanView = clean && view !== 'focus' && view !== 'studio';

  const attachClock = useCallback((clock: EmbedClock | null) => {
    streamRef.current?.attachEmbed(clock);
    useWatchStore.getState().setClockReady(!!clock);
  }, []);

  const selectCameraPreset = useCallback((preset: CameraPreset) => {
    useWatchStore.getState().setCameraPreset(preset);
    rendererRef.current?.setCameraPreset(preset);
  }, []);

  const resetCamera = useCallback(() => {
    if (useWatchStore.getState().layout === 'studio') {
      useWatchStore.getState().setCameraPreset(null);
      rendererRef.current?.resetCamera();
    } else selectCameraPreset('sandbox');
  }, [selectCameraPreset]);

  const changeLayout = useCallback((next: typeof layout) => {
    const state = useWatchStore.getState();
    const fromStudio = state.layout === 'studio';
    state.setLayout(next);
    if (next === 'studio') resetCamera();
    else if (fromStudio) selectCameraPreset('sandbox');
  }, [resetCamera, selectCameraPreset]);

  const seekDemo = useCallback((matchTimeSec: number) => {
    streamRef.current?.seekDemo(matchTimeSec);
  }, []);

  useEffect(() => {
    const container = canvasContainerRef.current;
    const video = videoRef.current;
    if (!container || !video) return;

    const scene = new ArenaScene(container, video, {
      onFrame: (now) => streamRef.current?.update(now),
      onManualCamera: () => useWatchStore.getState().setCameraPreset(null),
      onPlayerPick: id => {
        const store = useWatchStore.getState();
        store.selectPlayer(store.selectedPlayerId === id ? null : id);
      },
      onXRChange: (supported, presenting) => setXR({ supported, presenting }),
      onMapLoadProgress: (progress) => useWatchStore.getState().setMapLoadProgress(progress),
      onFloors: floors => useWatchStore.getState().setFloors(floors),
      onRadar: setRadar,
      onActiveFloor: index => useWatchStore.getState().setActiveFloor(index),
    }, rigs);
    const controller = createWatch3DStreamController(video, (frame) => scene.pushFrame(frame));
    rendererRef.current = scene;
    streamRef.current = controller;
    scene.setTimeline(controller.timeline);
    setTimeline(controller.timeline);

    const initial = useWatchStore.getState();
    scene.setQuality(initial.renderQuality);
    if (initial.cameraPreset) scene.setCameraPreset(initial.cameraPreset);
    void scene.setMap(initial.selectedMapId);
    scene.setDirectorMode(initial.directorEnabled);
    scene.setPov(initial.povId);
    scene.setRoofCut(initial.roofMode, initial.revealLower);
    scene.setCutHeight(initial.cutHeight);
    scene.setAnalysis(initial.selectedPlayerId, initial.showTrails, initial.showUtility);
    scene.setTacticalVisibility(initial);
    controller.setVolume(initial.volume, initial.isMuted);
    controller.setPlaying(initial.isPlaying);
    controller.setVideoDelaySec(initial.videoDelaySec);
    controller.setSyncLocked(initial.syncLocked);
    controller.setOffsetSec(initial.offsetSec);
    if (initial.sources.data) void controller.loadFrames(initial.sources.data);
    if (initial.sources.video) void controller.loadVideo(initial.sources.video);

    const unsubscribe = useWatchStore.subscribe((state, prev) => {
      if (state.renderQuality !== prev.renderQuality) scene.setQuality(state.renderQuality);
      if (state.selectedMapId !== prev.selectedMapId) void scene.setMap(state.selectedMapId);
      if (state.povId !== prev.povId) {
        if (!!state.povId !== !!prev.povId) setClean(!!state.povId && state.layout !== 'studio');
        scene.setPov(state.povId);
        if (!state.povId && state.cameraPreset === 'sandbox') scene.setCameraPreset('sandbox');
      }
      if (state.directorEnabled !== prev.directorEnabled) scene.setDirectorMode(state.directorEnabled);
      if (state.floorMode !== prev.floorMode) scene.setFloorMode(state.floorMode);
      if (state.cutHeight !== prev.cutHeight) scene.setCutHeight(state.cutHeight);
      if (state.selectedPlayerId !== prev.selectedPlayerId || state.showTrails !== prev.showTrails ||
          state.showUtility !== prev.showUtility) {
        scene.setAnalysis(state.selectedPlayerId, state.showTrails, state.showUtility);
      }
      if (state.roofMode !== prev.roofMode || state.revealLower !== prev.revealLower) {
        scene.setRoofCut(state.roofMode, state.revealLower);
      }
      if (state.showLabels !== prev.showLabels || state.showSightlines !== prev.showSightlines ||
          state.weaponView !== prev.weaponView) {
        scene.setTacticalVisibility(state);
      }
      if (state.volume !== prev.volume || state.isMuted !== prev.isMuted) {
        controller.setVolume(state.volume, state.isMuted);
      }
      if (state.isPlaying !== prev.isPlaying) controller.setPlaying(state.isPlaying);
      if (state.playbackRate !== prev.playbackRate) controller.setPlaybackRate(state.playbackRate);
      if (state.videoDelaySec !== prev.videoDelaySec) controller.setVideoDelaySec(state.videoDelaySec);
      if (state.syncLocked !== prev.syncLocked) controller.setSyncLocked(state.syncLocked);
      if (state.offsetSec !== prev.offsetSec) controller.setOffsetSec(state.offsetSec);
      if (state.sources !== prev.sources) {
        autoConnectedRef.current = true;
        const { data, video } = state.sources;
        if (data !== prev.sources.data || (data && !state.currentFrame && prev.errorMessage)) {
          setClean(false);
          void controller.loadFrames(data);
        }
        if (video !== prev.sources.video) {
          void controller.loadVideo(video);
          if (state.layout !== 'studio' && prev.layout === 'studio') selectCameraPreset('sandbox');
        }
      }
      if (!hosted && state.bridgeConnected && !autoConnectedRef.current) {
        autoConnectedRef.current = true;
        state.connect({ data: CSTV_SOURCE_PRESETS['singapore-a'].url, video: { kind: 'douyu', roomId: '6657' }, auto: false });
      }
    });

    const syncBridge = () => {
      const bridge = getWatch3DBridge();
      useWatchStore.getState().setBridgeStatus(Boolean(bridge), bridge?.version ?? null);
    };
    const stopListening = hosted ? listenToWatchPage(attachClock) : undefined;
    if (!hosted) syncBridge();
    const timer = hosted ? undefined : window.setInterval(syncBridge, 1500);

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (
        target
        && (target.matches('input:not([type=range])')
          || target.tagName === 'TEXTAREA'
          || target.tagName === 'SELECT'
          || target.isContentEditable)
      ) {
        return;
      }
      if (event.code === 'Space' && target && (target.tagName === 'BUTTON' || target.tagName === 'A')) {
        return;
      }

      const store = useWatchStore.getState();
      const digit = /^Digit\d$/.test(event.code);
      if (digit && event.shiftKey) return;
      if (digit && store.povId && store.currentFrame && store.layout !== 'focus') {
        const player = playerForNumber(store.currentFrame.players, Number(event.code.slice(-1)));
        if (player) store.setPov(player.id);
        return;
      }
      if (store.layout === 'focus' && ['Escape', 'Digit2', 'Digit3', 'Digit4', 'KeyV', 'KeyR'].includes(event.code)) {
        store.setLayout('split');
      }
      switch (event.code) {
        case 'KeyH':
          if (!event.repeat && store.layout !== 'focus' && store.layout !== 'studio') toggleClean();
          break;
        case 'Escape':
          setClean(false);
          break;
        case 'Space':
          if (event.repeat) return;
          if ((hosted || store.sources.video?.kind === 'online') && !store.clockReady && !store.sources.data) return;
          event.preventDefault();
          store.togglePlaying();
          break;
        case 'Digit1':
          if (store.layout === 'studio') selectCameraPreset('stream');
          else if (!hosted && store.sources.video) store.setLayout(store.layout === 'focus' ? 'split' : 'focus');
          break;
        case 'Digit2':
          selectCameraPreset('sandbox');
          break;
        case 'Digit3':
          selectCameraPreset('free');
          break;
        case 'Digit4':
          selectCameraPreset('overhead');
          break;
        case 'KeyV':
          if (!event.repeat && !scene.isXRPresenting) store.togglePov();
          break;
        case 'BracketLeft':
        case 'BracketRight': {
          if (store.floors.length < 2) break;
          const up = event.code === 'BracketRight';
          const last = store.floors.length - 1;
          const next = store.activeFloor === null ? (up ? last : 0) : store.activeFloor + (up ? 1 : -1);
          store.setFloorMode(next < 0 || next > last ? 'all' : next);
          break;
        }
        case 'KeyR':
          resetCamera();
          break;
        case 'KeyL':
          store.toggleLabels();
          break;
        case 'KeyC':
          if (!event.repeat) store.toggleRoofCut();
          break;
        default:
          break;
      }
    };
    window.addEventListener('keydown', onKeyDown);

    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.clearInterval(timer);
      stopListening?.();
      unsubscribe();
      scene.dispose();
      controller.dispose();
      rendererRef.current = null;
      streamRef.current = null;
      setTimeline(null);
    };
  }, [attachClock, resetCamera, rigs, selectCameraPreset, toggleClean]);

  async function toggleXR() {
    const renderer = rendererRef.current;
    if (!renderer || xrPending) return;
    setXRPending(true);
    try {
      useWatchStore.getState().setPov(null);
      await (renderer.isXRPresenting ? renderer.exitXR() : renderer.enterXR());
    } catch (error) {
      useWatchStore.getState().setErrorMessage(`WebXR: ${error instanceof Error ? error.message : String(error)}`);
    } finally {
      setXRPending(false);
    }
  }

  return (
    <div data-watch-panel={hosted || undefined} data-view={view} className="watch-app"
      data-pov={pov || undefined}
      data-clean={cleanView || undefined}
      onClick={event => {
        if (cleanView && pov && event.target instanceof HTMLCanvasElement &&
            canvasContainerRef.current?.contains(event.target)) setClean(false);
      }}>
      <ViewportStage
        canvasContainerRef={canvasContainerRef}
        rendererMounted={!!timeline}
        onRetryMap={() => void rendererRef.current?.setMap(useWatchStore.getState().selectedMapId)}
      >
        {timeline && <AnalysisTools timeline={timeline} seek={seekDemo}
          clean={cleanView} toggleClean={toggleClean}
          snapshot={() => rendererRef.current?.snapshot() ?? null} />}
        {!pov && <CutHeight />}
        {!cleanView && <InputHud />}
        {pov && radar && <Radar surface={radar} />}
        {pov && timeline && <PlayerHud timeline={timeline} />}
      </ViewportStage>
      <TopBar hosted={hosted} onLayout={changeLayout} rigs={rigs} />
      <Broadcast videoRef={videoRef} onClock={attachClock} onLayout={changeLayout} />
      {!pov && <FloorPicker />}
      <ControlDock
        killsOnly={cleanView && !!pov}
        timeline={timeline}
        xr={xr}
        xrPending={xrPending}
        onToggleXR={toggleXR}
        onSelectPreset={selectCameraPreset}
        onResetCamera={resetCamera}
        onSeekDemo={seekDemo}
        onCalibrate={() => streamRef.current?.calibrate()}
      />
    </div>
  );
}
