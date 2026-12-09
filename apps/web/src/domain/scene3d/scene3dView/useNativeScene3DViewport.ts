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
import { indexedTraces } from './combatEventIndex';
import { buildDroppedWeaponSchedules } from './droppedWeapons';
import {
  buildBombTransitions,
  buildBreakableTransitions,
  buildRoundDecalBuckets,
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
    () => {
      indexedTraces(frames, bulletTraces);
      return buildRoundDecalBuckets(rounds, bulletTraces, heDetonations, replayEvents, bombTransitions, frames);
    },
    [rounds, bulletTraces, heDetonations, replayEvents, bombTransitions, frames],
  );
  const roundDecalCacheRef = useRef<RoundDecalCache>({});
  const liveClock = playing ? readTick : null;
  const usesLiveClock = liveClock !== null;
  const committedTick = usesLiveClock ? null : tick;
  const snapshotInputs = useMemo(() => ({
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
    tickRate,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
    seekRevision,
  }), [
    frames, bulletTraces, heDetonations, dynamicProps, replayEvents, rounds, droppedWeaponSchedules,
    breakableTransitions, bombTransitions, roundDecalBuckets, cameraSamples, cameraDiagnostics, cameraPath,
    cameraAspectRatio, tickRate, mode, selectedPlayerId, showPlayers, showUtilities, showBomb, cutaway, seekRevision,
  ]);
  const inputsRef = useRef(snapshotInputs);
  const liveClockRef = useRef(liveClock);
  useLayoutEffect(() => {
    onFramePresentedRef.current = onFramePresented;
    onRendererReadyChangeRef.current = onRendererReadyChange;
    inputsRef.current = snapshotInputs;
    liveClockRef.current = liveClock;
  }, [onFramePresented, onRendererReadyChange, snapshotInputs, liveClock]);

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
    const pending = pendingSnapshotTickRef.current;
    if (pending === null) return null;
    pendingSnapshotTickRef.current = null;
    const currentTick = liveClockRef.current?.() ?? pending;
    lastPushedTickRef.current = currentTick;
    const snapshot = buildFrameSnapshot({
      ...inputsRef.current,
      roundDecalCache: roundDecalCacheRef.current,
      tick: currentTick,
    });
    return { tick: currentTick, snapshot };
  }, []);

  useLayoutEffect(() => {
    takePendingSnapshotRef.current = takePendingSnapshot;
  }, [takePendingSnapshot]);

  const pushFrame = useCallback((currentTick: number) => {
    lastPushedTickRef.current = currentTick;
    if (!api.available) {
      onFramePresentedRef.current?.(currentTick);
      return;
    }
    pendingSnapshotTickRef.current = currentTick;
    requestRender();
  }, [api, requestRender]);

  // A live clock owns animation ticks. React publications only supply ticks when
  // paused or when this caller has no live clock. Seeks arrive via snapshotInputs.
  useEffect(() => {
    if (!active || loadingMap) return;
    const nextTick = liveClockRef.current?.() ?? committedTick;
    if (nextTick !== null) pushFrame(nextTick);
  }, [active, loadingMap, usesLiveClock, committedTick, snapshotInputs, pushFrame]);

  // Continuous rAF tick sync during playback (deduplicated by lastTick & paused when document.hidden)
  // and focused-viewport WASD/QE flight.
  useEffect(() => {
    if (!active || loadingMap || !api.available) return;
    const keys = pressedKeysRef.current;
    let rafId = 0;
    let lastMs = performance.now();

    const step = (now: number) => {
      rafId = 0;
      if (typeof document !== 'undefined' && document.hidden) return;
      const dt = Math.min(0.1, Math.max(0.001, (now - lastMs) / 1000));
      lastMs = now;
      const nextTick = liveClockRef.current?.();
      if (nextTick !== undefined && nextTick !== lastPushedTickRef.current) {
        pushFrame(nextTick);
      }
      if (keys.size > 0 && inputsRef.current.mode === SCENE3D_MODES.free) {
        const forward = (keys.has('KeyW') ? 1 : 0) - (keys.has('KeyS') ? 1 : 0);
        const right = (keys.has('KeyD') ? 1 : 0) - (keys.has('KeyA') ? 1 : 0);
        const up = (keys.has('KeyE') ? 1 : 0) - (keys.has('KeyQ') ? 1 : 0);
        if (forward !== 0 || right !== 0 || up !== 0) {
          void api
            .cameraInput(viewportId, { kind: 'move', forward, right, up, dt })
            .then(() => requestRender());
        }
      }
      if (usesLiveClock || keys.size > 0) {
        rafId = requestAnimationFrame(step);
      }
    };

    const wake = () => {
      if (rafId !== 0) return;
      if (typeof document !== 'undefined' && document.hidden) return;
      if (usesLiveClock || keys.size > 0) {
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
    if (usesLiveClock || keys.size > 0) {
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
  }, [active, loadingMap, api, viewportId, usesLiveClock, pushFrame, requestRender]);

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
