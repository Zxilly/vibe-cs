import { useEffect, useRef, useState } from 'react';
import { ControlDock } from './components/ControlDock';
import { TopBar } from './components/TopBar';
import { ViewportStage } from './components/ViewportStage';
import { useWatchStore } from './store/useWatchStore';
import { getWatch3DBridge } from './types/bridge';
import type {
  Watch3DRendererHandle,
  Watch3DRuntimeFactory,
  Watch3DStreamControllerHandle,
} from './types/runtime';

export interface AppProps {
  /**
   * Optional runtime adapter injected by downstream renderer (`src/renderer/**`)
   * and streaming/CSTV/sync modules (`src/cstv/**`, `src/player/**`, `src/sync/**`).
   */
  runtime?: Watch3DRuntimeFactory;
}

export function App({ runtime }: AppProps) {
  const canvasContainerRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  const rendererRef = useRef<Watch3DRendererHandle | null>(null);
  const streamRef = useRef<Watch3DStreamControllerHandle | null>(null);
  const autoConnectedRef = useRef(false);
  const [rendererMounted, setRendererMounted] = useState(false);
  const [xr, setXR] = useState({ supported: false, presenting: false });
  const [xrPending, setXRPending] = useState(false);

  const selectedMapId = useWatchStore((s) => s.selectedMapId);
  const renderQuality = useWatchStore((s) => s.renderQuality);
  const cameraPreset = useWatchStore((s) => s.cameraPreset);
  const directorEnabled = useWatchStore((s) => s.directorEnabled);
  const cameraPresetNonce = useWatchStore((s) => s.cameraPresetNonce);
  const cameraResetNonce = useWatchStore((s) => s.cameraResetNonce);
  const roofCutEnabled = useWatchStore((s) => s.roofCutEnabled);
  const roofCutZ = useWatchStore((s) => s.roofCutZ);
  const showLabels = useWatchStore((s) => s.showLabels);
  const showSightlines = useWatchStore((s) => s.showSightlines);
  const isPlaying = useWatchStore((s) => s.isPlaying);
  const volume = useWatchStore((s) => s.volume);
  const isMuted = useWatchStore((s) => s.isMuted);
  const videoDelaySec = useWatchStore((s) => s.videoDelaySec);
  const syncOffsetMs = useWatchStore((s) => s.syncOffsetMs);
  const syncLocked = useWatchStore((s) => s.syncLocked);
  const bridgeConnected = useWatchStore((s) => s.bridgeConnected);
  const seekTargetSec = useWatchStore((s) => s.seekTargetSec);
  const seekNonce = useWatchStore((s) => s.seekNonce);
  const connectNonce = useWatchStore((s) => s.connectNonce);
  const localDemoFile = useWatchStore((s) => s.localDemoFile);
  const localVideoFile = useWatchStore((s) => s.localVideoFile);

  // Detect Tampermonkey bridge injection (sync + delayed injection check)
  useEffect(() => {
    const syncBridge = () => {
      const bridge = getWatch3DBridge();
      useWatchStore.getState().setBridgeStatus(Boolean(bridge), bridge?.version ?? null);
    };

    syncBridge();
    const timer = window.setInterval(syncBridge, 1500);
    return () => window.clearInterval(timer);
  }, []);

  // Mount Three.js renderer & stream controller when runtime adapters are provided
  useEffect(() => {
    const container = canvasContainerRef.current;
    const video = videoRef.current;
    if (!container || !video) {
      return;
    }

    if (runtime?.mountRenderer) {
      const handle = runtime.mountRenderer(container, video, {
        onFrame: now => streamRef.current?.update(now),
        onManualCamera: () => useWatchStore.getState().setDirectorEnabled(false),
        onXRChange: (supported, presenting) => setXR({ supported, presenting }),
        onMapLoadProgress: (progress) => useWatchStore.getState().setMapLoadProgress(progress),
      });
      rendererRef.current = handle;
      setRendererMounted(true);
    }

    if (runtime?.createStreamController) {
      streamRef.current = runtime.createStreamController(video, (frame) => {
        rendererRef.current?.pushFrame(frame);
      });
    }

    return () => {
      rendererRef.current?.dispose();
      rendererRef.current = null;
      setRendererMounted(false);

      streamRef.current?.dispose();
      streamRef.current = null;
    };
  }, [runtime]);

  // Sync store state into mounted renderer
  useEffect(() => {
    rendererRef.current?.setQuality(renderQuality);
  }, [renderQuality, rendererMounted]);

  useEffect(() => {
    void rendererRef.current?.setMap(selectedMapId);
  }, [selectedMapId, rendererMounted]);

  useEffect(() => {
    if (!rendererMounted || cameraPresetNonce === 0) return;
    rendererRef.current?.setCameraPreset(cameraPreset);
  }, [cameraPreset, cameraPresetNonce, rendererMounted]);

  useEffect(() => {
    if (cameraResetNonce > 0) {
      rendererRef.current?.resetCamera();
    }
  }, [cameraResetNonce]);

  useEffect(() => {
    rendererRef.current?.setDirectorMode(directorEnabled);
  }, [directorEnabled, rendererMounted]);

  useEffect(() => {
    rendererRef.current?.setRoofCut(roofCutEnabled, roofCutZ);
  }, [roofCutEnabled, roofCutZ, rendererMounted]);

  useEffect(() => {
    rendererRef.current?.setTacticalVisibility({ showLabels, showSightlines });
  }, [showLabels, showSightlines, rendererMounted]);

  // Sync playback & audio controls into stream controller / video element
  useEffect(() => {
    const video = videoRef.current;
    if (video) {
      video.volume = volume;
      video.muted = isMuted;
    }
    streamRef.current?.setVolume(volume, isMuted);
  }, [volume, isMuted]);

  useEffect(() => {
    streamRef.current?.setPlaying(isPlaying);
  }, [isPlaying]);

  useEffect(() => {
    streamRef.current?.setVideoDelaySec(videoDelaySec);
  }, [videoDelaySec]);

  useEffect(() => {
    streamRef.current?.setSyncOffsetMs(syncOffsetMs);
  }, [syncOffsetMs]);

  useEffect(() => {
    streamRef.current?.setSyncLocked(syncLocked);
  }, [syncLocked]);

  useEffect(() => {
    if (seekNonce > 0 && seekTargetSec !== null) {
      streamRef.current?.seekDemo(seekTargetSec);
    }
  }, [seekNonce, seekTargetSec]);

  // Auto-connect default Douyu room + CSTV on startup once bridge & stream controller are ready
  useEffect(() => {
    if (!rendererMounted || !bridgeConnected || autoConnectedRef.current) return;
    autoConnectedRef.current = true;
    useWatchStore.getState().requestConnect();
  }, [rendererMounted, bridgeConnected]);

  // Trigger live connection when user clicks Connect
  useEffect(() => {
    if (connectNonce === 0) {
      return;
    }
    const state = useWatchStore.getState();
    const controller = streamRef.current;
    if (!controller) {
      state.setStatusMessage(
        `已配置目标：斗鱼 ${state.roomId || '未填'} · ${state.cstvUrl || '本地模式'}`,
      );
      return;
    }

    const tasks: Promise<void>[] = [];
    if (state.roomId) {
      tasks.push(controller.connectDouyu(state.roomId));
    }
    if (state.cstvPreset !== 'demo' && state.cstvUrl) {
      tasks.push(controller.connectCstv(state.cstvUrl));
    }
    void Promise.allSettled(tasks);
  }, [connectNonce]);

  useEffect(() => {
    if (localDemoFile) {
      void streamRef.current?.loadLocalDemo(localDemoFile);
    }
  }, [localDemoFile]);

  useEffect(() => {
    if (localVideoFile) {
      void streamRef.current?.loadLocalVideo(localVideoFile);
    }
  }, [localVideoFile]);

  // Keyboard shortcuts (ignored while typing in inputs/selects)
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.tagName === 'SELECT' ||
          target.isContentEditable)
      ) {
        return;
      }

      const store = useWatchStore.getState();
      switch (event.code) {
        case 'Space':
          event.preventDefault();
          store.togglePlaying();
          break;
        case 'Digit1':
          store.setCameraPreset('stream');
          break;
        case 'Digit2':
          store.setCameraPreset('sandbox');
          break;
        case 'Digit3':
          store.setCameraPreset('free');
          break;
        case 'KeyR':
          store.requestCameraReset();
          break;
        case 'KeyL':
          store.toggleLabels();
          break;
        case 'KeyC':
          store.toggleRoofCut();
          break;
        default:
          break;
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  async function toggleXR() {
    const renderer = rendererRef.current;
    if (!renderer || xrPending) return;
    setXRPending(true);
    try {
      await (renderer.isXRPresenting ? renderer.exitXR() : renderer.enterXR());
    } catch (error) {
      useWatchStore.getState().setErrorMessage(`WebXR: ${error instanceof Error ? error.message : error}`);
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
      />
      <TopBar />
      <ControlDock xr={xr} xrPending={xrPending} onToggleXR={toggleXR} />
    </div>
  );
}

export default App;
