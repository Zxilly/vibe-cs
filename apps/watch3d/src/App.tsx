import { useCallback, useEffect, useRef, useState } from 'react';
import { ControlDock } from './components/ControlDock';
import { FloorPicker } from './components/FloorPicker';
import { TopBar } from './components/TopBar';
import { ViewportStage } from './components/ViewportStage';
import { ArenaScene } from './renderer/ArenaScene';
import { useWatchStore } from './store/useWatchStore';
import { createWatch3DStreamController } from './sync/StreamController';
import { getWatch3DBridge } from './types/bridge';
import type { CameraPreset } from './types/sandbox';

type StreamController = ReturnType<typeof createWatch3DStreamController>;

export function App() {
  const canvasContainerRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  const rendererRef = useRef<ArenaScene | null>(null);
  const streamRef = useRef<StreamController | null>(null);
  const autoConnectedRef = useRef(false);
  const [rendererMounted, setRendererMounted] = useState(false);
  const [xr, setXR] = useState({ supported: false, presenting: false });
  const [xrPending, setXRPending] = useState(false);

  const connectStreams = useCallback(() => {
    const controller = streamRef.current;
    if (!controller) return;
    const state = useWatchStore.getState();
    state.setErrorMessage(null);
    const tasks: Promise<void>[] = [];
    if (state.roomId) tasks.push(controller.connectDouyu(state.roomId));
    if (state.cstvPreset !== 'demo' && state.cstvUrl) tasks.push(controller.connectCstv(state.cstvUrl));
    void Promise.allSettled(tasks);
  }, []);

  const selectCameraPreset = useCallback((preset: CameraPreset) => {
    useWatchStore.getState().setCameraPreset(preset);
    rendererRef.current?.setCameraPreset(preset);
  }, []);

  const resetCamera = useCallback(() => {
    useWatchStore.getState().setCameraPreset(null);
    rendererRef.current?.resetCamera();
  }, []);

  const seekDemo = useCallback((matchTimeSec: number) => {
    const { demoTimeline, setDemoTimeline } = useWatchStore.getState();
    if (demoTimeline) setDemoTimeline({ ...demoTimeline, currentSec: matchTimeSec });
    streamRef.current?.seekDemo(matchTimeSec);
  }, []);

  useEffect(() => {
    const container = canvasContainerRef.current;
    const video = videoRef.current;
    if (!container || !video) return;

    const scene = new ArenaScene(container, video, {
      onFrame: (now) => streamRef.current?.update(now),
      onManualCamera: () => useWatchStore.getState().setCameraPreset(null),
      onXRChange: (supported, presenting) => setXR({ supported, presenting }),
      onMapLoadProgress: (progress) => useWatchStore.getState().setMapLoadProgress(progress),
      onFloors: floors => useWatchStore.getState().setFloors(floors),
      onActiveFloor: index => useWatchStore.getState().setActiveFloor(index),
    });
    const controller = createWatch3DStreamController(video, (frame) => scene.pushFrame(frame));
    rendererRef.current = scene;
    streamRef.current = controller;
    setRendererMounted(true);

    const initial = useWatchStore.getState();
    scene.setQuality(initial.renderQuality);
    void scene.setMap(initial.selectedMapId);
    scene.setDirectorMode(initial.directorEnabled);
    scene.setRoofCut(initial.roofMode, initial.revealLower);
    scene.setTacticalVisibility({ showLabels: initial.showLabels, showSightlines: initial.showSightlines });
    controller.setVolume(initial.volume, initial.isMuted);
    controller.setPlaying(initial.isPlaying);
    controller.setVideoDelaySec(initial.videoDelaySec);
    controller.setSyncLocked(initial.syncLocked);
    if (initial.localDemoFile) void controller.loadLocalDemo(initial.localDemoFile);
    if (initial.localVideoFile) void controller.loadLocalVideo(initial.localVideoFile);

    const unsubscribe = useWatchStore.subscribe((state, prev) => {
      if (state.renderQuality !== prev.renderQuality) scene.setQuality(state.renderQuality);
      if (state.selectedMapId !== prev.selectedMapId) void scene.setMap(state.selectedMapId);
      if (state.directorEnabled !== prev.directorEnabled) scene.setDirectorMode(state.directorEnabled);
      if (state.floorMode !== prev.floorMode) scene.setFloorMode(state.floorMode);
      if (state.roofMode !== prev.roofMode || state.revealLower !== prev.revealLower) {
        scene.setRoofCut(state.roofMode, state.revealLower);
      }
      if (state.showLabels !== prev.showLabels || state.showSightlines !== prev.showSightlines) {
        scene.setTacticalVisibility({ showLabels: state.showLabels, showSightlines: state.showSightlines });
      }
      if (state.volume !== prev.volume || state.isMuted !== prev.isMuted) {
        controller.setVolume(state.volume, state.isMuted);
      }
      if (state.isPlaying !== prev.isPlaying) controller.setPlaying(state.isPlaying);
      if (state.videoDelaySec !== prev.videoDelaySec) controller.setVideoDelaySec(state.videoDelaySec);
      if (state.syncLocked !== prev.syncLocked) controller.setSyncLocked(state.syncLocked);
      if (state.localDemoFile && state.localDemoFile !== prev.localDemoFile) {
        void controller.loadLocalDemo(state.localDemoFile);
      }
      if (state.localVideoFile && state.localVideoFile !== prev.localVideoFile) {
        void controller.loadLocalVideo(state.localVideoFile);
      }
      if (state.bridgeConnected && !autoConnectedRef.current) {
        autoConnectedRef.current = true;
        connectStreams();
      }
    });

    const syncBridge = () => {
      const bridge = getWatch3DBridge();
      useWatchStore.getState().setBridgeStatus(Boolean(bridge), bridge?.version ?? null);
    };
    syncBridge();
    const timer = window.setInterval(syncBridge, 1500);

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (
        target
        && (target.tagName === 'INPUT'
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
      switch (event.code) {
        case 'Space':
          event.preventDefault();
          store.togglePlaying();
          break;
        case 'Digit1':
          selectCameraPreset('stream');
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
      unsubscribe();
      scene.dispose();
      controller.dispose();
      rendererRef.current = null;
      streamRef.current = null;
      setRendererMounted(false);
    };
  }, [connectStreams, resetCamera, selectCameraPreset]);

  async function toggleXR() {
    const renderer = rendererRef.current;
    if (!renderer || xrPending) return;
    setXRPending(true);
    try {
      await (renderer.isXRPresenting ? renderer.exitXR() : renderer.enterXR());
    } catch (error) {
      useWatchStore.getState().setErrorMessage(`WebXR: ${error instanceof Error ? error.message : String(error)}`);
    } finally {
      setXRPending(false);
    }
  }

  return (
    <div className="relative h-full w-full overflow-hidden bg-[#05080f]">
      <ViewportStage
        canvasContainerRef={canvasContainerRef}
        videoRef={videoRef}
        rendererMounted={rendererMounted}
        onRetryMap={() => void rendererRef.current?.setMap(useWatchStore.getState().selectedMapId)}
      />
      <TopBar onConnect={connectStreams} />
      <FloorPicker />
      <ControlDock
        xr={xr}
        xrPending={xrPending}
        onToggleXR={toggleXR}
        onSelectPreset={selectCameraPreset}
        onResetCamera={resetCamera}
        onSeekDemo={seekDemo}
      />
    </div>
  );
}
