import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from 'react';

import type {
  CameraPoseDiagnostic,
  CameraSample,
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
} from '../../../shared/desktop/dto';
import type { TickRange } from '../../map/replayModel';
import type { NativeRendererInfo, NativeScene3DApi } from '../nativeScene3d';
import { toNativeRenderQuality, type Scene3DQualitySettings } from '../scene3dQuality';
import type { PlayerReplayEvents, Scene3DMode, Scene3DState } from '../types';
import { buildFrameSnapshot } from './buildFrameSnapshot';
import { buildCameraPathSamples, SCENE3D_MODES } from './cameraMath';
import { buildDroppedWeaponSchedules } from './droppedWeapons';
import {
  buildBombTransitions,
  buildBreakableTransitions,
  buildRoundDecalBuckets,
  EMPTY_EVENTS,
  type RoundDecalCache,
} from './roundEvents';
import {
  useViewportCanvasPump,
  type PendingRenderSnapshot,
} from './useViewportCanvasPump';

export interface UseNativeScene3DViewportParams {
  readonly api: NativeScene3DApi;
  readonly quality: Scene3DQualitySettings;
  readonly mapName: string | null;
  readonly frames: readonly ReplayFrameRecord[];
  readonly bulletTraces: readonly ReplayBulletTrace[];
  readonly heDetonations: readonly ReplayHeDetonation[];
  readonly dynamicProps: Scene3DState['dynamicProps'];
  readonly replayEvents: PlayerReplayEvents | undefined;
  readonly rounds: readonly TickRange[] | undefined;
  readonly tick: number;
  readonly readTick: (() => number) | null;
  readonly playing: boolean;
  readonly seekRevision: number;
  readonly tickRate: number;
  readonly selectedPlayerId: string | null;
  readonly cameraSamples: readonly CameraSample[] | null;
  readonly cameraAspectRatio: number | null;
  readonly cameraDiagnostics: readonly CameraPoseDiagnostic[] | null;
  readonly showPlayers: boolean;
  readonly showUtilities: boolean;
  readonly showBomb: boolean;
  readonly mode: Scene3DMode;
  readonly cutaway: boolean;
  readonly resetToken: number;
  readonly active: boolean;
  readonly surfaceVisible?: boolean;
  readonly onFramePresented: ((tick: number) => void) | undefined;
  readonly onRendererReadyChange: ((ready: boolean) => void) | undefined;
}

export interface NativeScene3DViewportHandle {
  readonly viewportId: string;
  readonly viewportRef: RefObject<HTMLDivElement | null>;
  readonly canvasRef: RefObject<HTMLCanvasElement | null>;
  readonly pressedKeysRef: RefObject<Set<string>>;
  readonly wakeFlyLoopRef: RefObject<(() => void) | null>;
  readonly shouldRender: boolean;
  readonly loadingMap: boolean;
  readonly errorText: string | null;
  readonly rendererInfo: NativeRendererInfo | null;
  readonly requestRender: () => void;
  readonly retryMapLoad: () => void;
}

export function useNativeScene3DViewport({
  api,
  quality,
  mapName,
  frames,
  bulletTraces,
  heDetonations,
  dynamicProps,
  replayEvents,
  rounds,
  tick,
  readTick,
  playing,
  seekRevision,
  tickRate,
  selectedPlayerId,
  cameraSamples,
  cameraAspectRatio,
  cameraDiagnostics,
  showPlayers,
  showUtilities,
  showBomb,
  mode,
  cutaway,
  resetToken,
  active,
  surfaceVisible = true,
  onFramePresented,
  onRendererReadyChange,
}: UseNativeScene3DViewportParams): NativeScene3DViewportHandle {
  const lastPushedTickRef = useRef<number>(Number.NaN);
  const pendingSnapshotTickRef = useRef<number | null>(null);
  const snapshotDirtyRef = useRef<boolean>(false);
  const pressedKeysRef = useRef<Set<string>>(new Set());
  const wakeFlyLoopRef = useRef<(() => void) | null>(null);
  const onFramePresentedRef = useRef(onFramePresented);
  const onRendererReadyChangeRef = useRef(onRendererReadyChange);
  const takePendingSnapshotRef = useRef<(() => PendingRenderSnapshot | null) | undefined>(undefined);

  const [mapLoad, setMapLoad] = useState<{
    readonly requestKey: string | null;
    readonly status: 'ready' | 'error';
    readonly error: string | null;
    readonly info: NativeRendererInfo | null;
  }>({ requestKey: null, status: 'ready', error: null, info: null });
  const [retryCounter, setRetryCounter] = useState(0);

  // Active viewports (including hidden pre-warm slots where active=true, presented=false) render!
  // Frozen presented slots (active=false, presented=true) keep their painted canvas until unmounted.
  const shouldRender = active;
  const activeMapKey = api.available && mapName !== null ? `${mapName}#${retryCounter}` : null;
  const loadingMap = activeMapKey !== null && mapLoad.requestKey !== activeMapKey;
  const errorText = activeMapKey !== null && mapLoad.requestKey === activeMapKey ? mapLoad.error : null;
  const rendererInfo = activeMapKey !== null && mapLoad.requestKey === activeMapKey ? mapLoad.info : null;

  const {
    viewportId,
    viewportRef,
    canvasRef,
    pendingPresentedTickRef,
    requestRender,
  } = useViewportCanvasPump({
    api,
    shouldRender,
    loadingMap,
    surfaceVisible: surfaceVisible && errorText === null,
    onFramePresentedRef,
    takePendingSnapshotRef,
  });

  const cameraPath = useMemo(
    () => buildCameraPathSamples(cameraSamples, cameraDiagnostics),
    [cameraSamples, cameraDiagnostics],
  );
  const droppedWeaponSchedules = useMemo(
    () => buildDroppedWeaponSchedules(frames, replayEvents, rounds, tickRate),
    [frames, replayEvents, rounds, tickRate],
  );
  const breakableTransitions = useMemo(
    () => buildBreakableTransitions(dynamicProps),
    [dynamicProps],
  );
  const bombTransitions = useMemo(
    () => buildBombTransitions(frames, rounds),
    [frames, rounds],
  );
  const roundDecalBuckets = useMemo(
    () => buildRoundDecalBuckets(rounds, bulletTraces, heDetonations, replayEvents, bombTransitions, frames),
    [rounds, bulletTraces, heDetonations, replayEvents, bombTransitions, frames],
  );
  const roundDecalCacheRef = useRef<RoundDecalCache>({
    roundKey: -2,
    count: -1,
    revision: 0,
    events: EMPTY_EVENTS,
    source: null,
  });

  const stateRef = useRef({
    frames,
    bulletTraces,
    heDetonations,
    dynamicProps,
    replayEvents,
    rounds,
    droppedWeaponSchedules,
    breakableTransitions,
    bombTransitions,
    roundDecalBuckets,
    cameraSamples,
    cameraDiagnostics,
    cameraPath,
    cameraAspectRatio,
    tick,
    readTick,
    playing,
    tickRate,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
  });
  useLayoutEffect(() => {
    onFramePresentedRef.current = onFramePresented;
    onRendererReadyChangeRef.current = onRendererReadyChange;
    stateRef.current = {
      frames,
      bulletTraces,
      heDetonations,
      dynamicProps,
      replayEvents,
      rounds,
      droppedWeaponSchedules,
      breakableTransitions,
      bombTransitions,
      roundDecalBuckets,
      cameraSamples,
      cameraDiagnostics,
      cameraPath,
      cameraAspectRatio,
      tick,
      readTick,
      playing,
      tickRate,
      mode,
      selectedPlayerId,
      showPlayers,
      showUtilities,
      showBomb,
      cutaway,
    };
  });

  // Push render quality settings for this viewport session and trigger a fresh frame.
  useEffect(() => {
    if (!api.available) return;
    void api.setQuality(viewportId, toNativeRenderQuality(quality)).then(() => requestRender());
  }, [api, viewportId, quality, requestRender]);

  // Load map into the shared GPU scene (never calls unloadMap when a single viewport has mapName=null).
  useEffect(() => {
    if (!api.available) {
      onRendererReadyChangeRef.current?.(false);
      return;
    }
    if (mapName === null || activeMapKey === null) {
      onRendererReadyChangeRef.current?.(true);
      requestRender();
      return;
    }
    let cancelled = false;
    onRendererReadyChangeRef.current?.(false);
    void (async () => {
      try {
        await api.loadMap(mapName);
        if (cancelled) return;
        const info = await api.info().catch(() => null);
        if (cancelled) return;
        setMapLoad({ requestKey: activeMapKey, status: 'ready', error: null, info });
        onRendererReadyChangeRef.current?.(true);
      } catch (err) {
        if (cancelled) return;
        setMapLoad({
          requestKey: activeMapKey,
          status: 'error',
          error: err instanceof Error ? err.message : String(err),
          info: null,
        });
        onRendererReadyChangeRef.current?.(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [api, mapName, activeMapKey, requestRender]);

  // Reset camera when parent bumps resetToken.
  useEffect(() => {
    if (resetToken <= 0 || !api.available) return;
    void api.cameraInput(viewportId, { kind: 'reset' }).then(() => requestRender());
  }, [api, viewportId, resetToken, requestRender]);

  // Build the latest scene snapshot lazily right when the GPU frame pump starts a new frame,
  // avoiding wasted JSON serialization during playback and halving Tauri IPC round-trips.
  const takePendingSnapshot = useCallback((): PendingRenderSnapshot | null => {
    if (!snapshotDirtyRef.current) return null;
    snapshotDirtyRef.current = false;
    const s = stateRef.current;
    const live = s.readTick?.();
    const pending = pendingSnapshotTickRef.current;
    const currentTick =
      s.playing && live !== undefined
        ? live
        : (pending ?? live ?? s.tick);
    pendingSnapshotTickRef.current = null;
    lastPushedTickRef.current = currentTick;
    pendingPresentedTickRef.current = currentTick;
    const snapshot = buildFrameSnapshot({
      frames: s.frames,
      bulletTraces: s.bulletTraces,
      heDetonations: s.heDetonations,
      dynamicProps: s.dynamicProps,
      replayEvents: s.replayEvents,
      rounds: s.rounds,
      droppedWeaponSchedules: s.droppedWeaponSchedules,
      breakableTransitions: s.breakableTransitions,
      bombTransitions: s.bombTransitions,
      roundDecalBuckets: s.roundDecalBuckets,
      roundDecalCache: roundDecalCacheRef.current,
      cameraSamples: s.cameraSamples,
      cameraDiagnostics: s.cameraDiagnostics,
      cameraPath: s.cameraPath,
      cameraAspectRatio: s.cameraAspectRatio,
      tick: currentTick,
      tickRate: s.tickRate,
      mode: s.mode,
      selectedPlayerId: s.selectedPlayerId,
      showPlayers: s.showPlayers,
      showUtilities: s.showUtilities,
      showBomb: s.showBomb,
      cutaway: s.cutaway,
    });
    return { tick: currentTick, snapshot };
  }, [pendingPresentedTickRef]);

  useLayoutEffect(() => {
    takePendingSnapshotRef.current = takePendingSnapshot;
  }, [takePendingSnapshot]);

  const pushFrame = useCallback(
    (explicitTick?: number) => {
      const s = stateRef.current;
      const currentTick = explicitTick ?? s.readTick?.() ?? s.tick;
      lastPushedTickRef.current = currentTick;
      if (!api.available) {
        onFramePresentedRef.current?.(currentTick);
        return;
      }
      pendingSnapshotTickRef.current = currentTick;
      snapshotDirtyRef.current = true;
      requestRender();
    },
    [api, requestRender],
  );

  // Sync non-playback tick updates (paused scrub, step, initial mount, or callers without readTick).
  // While actively playing with a live rAF clock (`readTick`), React's 30 Hz `tick` prop lags behind
  // `liveTick.current`; pushing that stale `tick` would jump backward 30x/sec and reset Rust
  // `PlayerAnimManager` gait/action state on every React commit.
  useEffect(() => {
    if (!active || loadingMap) return;
    if (playing && stateRef.current.readTick !== null) return;
    pushFrame(tick);
  }, [active, loadingMap, playing, pushFrame, tick]);

  // Sync explicit seeks and scene configuration/data changes immediately using the freshest tick.
  useEffect(() => {
    if (!active || loadingMap) return;
    const s = stateRef.current;
    const nextTick = playing && s.readTick !== null ? s.readTick() : s.tick;
    pushFrame(nextTick);
  }, [
    active,
    loadingMap,
    playing,
    pushFrame,
    seekRevision,
    frames,
    bulletTraces,
    heDetonations,
    dynamicProps,
    replayEvents,
    rounds,
    cameraSamples,
    cameraDiagnostics,
    cameraPath,
    cameraAspectRatio,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
  ]);

  // Continuous rAF tick sync during playback (deduplicated by lastTick & paused when document.hidden)
  // and focused-viewport WASD/QE flight.
  useEffect(() => {
    if (!active || !api.available) return;
    const keys = pressedKeysRef.current;
    let rafId = 0;
    let lastMs = performance.now();

    const step = (now: number) => {
      rafId = 0;
      if (typeof document !== 'undefined' && document.hidden) return;
      const dt = Math.min(0.1, Math.max(0.001, (now - lastMs) / 1000));
      lastMs = now;
      if (playing) {
        const nextTick = stateRef.current.readTick?.() ?? stateRef.current.tick;
        if (nextTick !== lastPushedTickRef.current) {
          pushFrame(nextTick);
        }
      }
      if (keys.size > 0 && stateRef.current.mode === SCENE3D_MODES.free) {
        const forward = (keys.has('KeyW') ? 1 : 0) - (keys.has('KeyS') ? 1 : 0);
        const right = (keys.has('KeyD') ? 1 : 0) - (keys.has('KeyA') ? 1 : 0);
        const up = (keys.has('KeyE') ? 1 : 0) - (keys.has('KeyQ') ? 1 : 0);
        if (forward !== 0 || right !== 0 || up !== 0) {
          void api
            .cameraInput(viewportId, { kind: 'move', forward, right, up, dt })
            .then(() => requestRender());
        }
      }
      if (playing || keys.size > 0) {
        rafId = requestAnimationFrame(step);
      }
    };

    const wake = () => {
      if (rafId !== 0) return;
      if (typeof document !== 'undefined' && document.hidden) return;
      if (playing || keys.size > 0) {
        lastMs = performance.now();
        rafId = requestAnimationFrame(step);
      }
    };

    wakeFlyLoopRef.current = wake;
    const onVisibilityChange = () => {
      if (document.hidden) {
        if (rafId !== 0) {
          cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else {
        wake();
      }
    };

    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }
    if (playing || keys.size > 0) {
      wake();
    }
    return () => {
      wakeFlyLoopRef.current = null;
      if (rafId !== 0) cancelAnimationFrame(rafId);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      keys.clear();
    };
  }, [active, api, viewportId, playing, pushFrame, requestRender]);

  const retryMapLoad = useCallback(() => {
    setRetryCounter((n) => n + 1);
  }, []);

  return {
    viewportId,
    viewportRef,
    canvasRef,
    pressedKeysRef,
    wakeFlyLoopRef,
    shouldRender,
    loadingMap,
    errorText,
    rendererInfo,
    requestRender,
    retryMapLoad,
  };
}
