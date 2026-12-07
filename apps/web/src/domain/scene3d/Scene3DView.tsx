import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
  type WheelEvent as ReactWheelEvent,
} from 'react';

import { Button, Checkbox, NativeSelect, cn } from '../../design/primitives';
import type {
  CameraPoseDiagnostic,
  CameraSample,
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
} from '../../shared/desktop/dto';
import { frameIndexAtTick, type TickRange } from '../map/replayModel';
import {
  acquireNativeViewportTransparency,
  getNativeScene3DApi,
  readThemeBackdropRgba,
  type NativeBombState,
  type NativeCameraSample,
  type NativePlayerState,
  type NativePropState,
  type NativeRendererInfo,
  type NativeSceneFrameSnapshot,
  type NativeTracerState,
  type NativeUtilityState,
} from './nativeScene3d';
import { Scene3DQualityPopover } from './Scene3DQualityPopover';
import { toNativeRenderQuality, useScene3DQuality } from './scene3dQuality';
import type { PlayerReplayEvents, Scene3DMode, Scene3DState } from './types';

const SCENE3D_MODES = {
  free: 'free',
  follow: 'follow',
  camera: 'camera',
} as const satisfies Record<Scene3DMode, Scene3DMode>;

function isScene3DMode(value: string): value is Scene3DMode {
  return value === SCENE3D_MODES.free || value === SCENE3D_MODES.follow || value === SCENE3D_MODES.camera;
}

function lerpAngleDeg(a: number, b: number, alpha: number): number {
  let delta = ((b - a + 540) % 360) - 180;
  if (delta < -180) delta += 360;
  return a + delta * alpha;
}

function quaternionToSourceYawPitch(q: readonly [number, number, number, number]): { yaw: number; pitch: number } {
  const [x, y, z, w] = q;
  // Forward vector (+X in Source) rotated by unit quaternion q.
  const fx = 1 - 2 * (y * y + z * z);
  const fy = 2 * (x * y + w * z);
  const fz = 2 * (x * z - w * y);
  const yaw = (Math.atan2(fy, fx) * 180) / Math.PI;
  const pitch = (-Math.asin(Math.max(-1, Math.min(1, fz))) * 180) / Math.PI;
  return { yaw, pitch };
}

function sampleCameraAtTick(
  samples: readonly CameraSample[] | null,
  tick: number,
): NativeCameraSample | null {
  if (samples === null || samples.length === 0) return null;
  if (tick <= samples[0]!.tick) {
    const s = samples[0]!;
    const { yaw, pitch } = quaternionToSourceYawPitch(s.quaternion);
    return { tick: s.tick, position: [s.position.x, s.position.y, s.position.z], yaw, pitch, fov: s.fov };
  }
  const last = samples.at(-1)!;
  if (tick >= last.tick) {
    const { yaw, pitch } = quaternionToSourceYawPitch(last.quaternion);
    return { tick: last.tick, position: [last.position.x, last.position.y, last.position.z], yaw, pitch, fov: last.fov };
  }
  let lo = 0;
  let hi = samples.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (samples[mid]!.tick <= tick) lo = mid;
    else hi = mid;
  }
  const a = samples[lo]!;
  const b = samples[hi]!;
  const span = Math.max(1e-6, b.tick - a.tick);
  const alpha = Math.max(0, Math.min(1, (tick - a.tick) / span));
  const angA = quaternionToSourceYawPitch(a.quaternion);
  const angB = quaternionToSourceYawPitch(b.quaternion);
  return {
    tick,
    position: [
      a.position.x + (b.position.x - a.position.x) * alpha,
      a.position.y + (b.position.y - a.position.y) * alpha,
      a.position.z + (b.position.z - a.position.z) * alpha,
    ],
    yaw: lerpAngleDeg(angA.yaw, angB.yaw, alpha),
    pitch: angA.pitch + (angB.pitch - angA.pitch) * alpha,
    fov: a.fov + (b.fov - a.fov) * alpha,
  };
}

function buildFrameSnapshot(
  frames: readonly ReplayFrameRecord[],
  bulletTraces: readonly ReplayBulletTrace[],
  heDetonations: readonly ReplayHeDetonation[],
  dynamicProps: Scene3DState['dynamicProps'],
  cameraSamples: readonly CameraSample[] | null,
  cameraAspectRatio: number | null,
  tick: number,
  tickRate: number,
  mode: Scene3DMode,
  selectedPlayerId: string | null,
  showPlayers: boolean,
  showUtilities: boolean,
  showBomb: boolean,
  cutaway: boolean,
): NativeSceneFrameSnapshot {
  const players: NativePlayerState[] = [];
  const utilities: NativeUtilityState[] = [];
  const tracers: NativeTracerState[] = [];
  let bomb: NativeBombState | null = null;

  if (frames.length > 0) {
    const idx = Math.max(0, frameIndexAtTick(frames, tick));
    const frameA = frames[idx]!;
    const frameB = frames[Math.min(frames.length - 1, idx + 1)]!;
    const span = frameB.tick - frameA.tick;
    const alpha = span > 0 ? Math.max(0, Math.min(1, (tick - frameA.tick) / span)) : 0;
    const nextPlayersById = new Map(frameB.players.map((p) => [p.id, p]));

    for (const p of frameA.players) {
      const next = nextPlayersById.get(p.id);
      const interp = next !== undefined && next.alive === p.alive && alpha > 0;
      const team = p.side === 'CT' || p.side === 'T' ? p.side : p.team;
      players.push({
        id: p.id,
        team,
        alive: p.alive,
        position: interp
          ? [
            p.position[0] + (next.position[0] - p.position[0]) * alpha,
            p.position[1] + (next.position[1] - p.position[1]) * alpha,
            p.position[2] + (next.position[2] - p.position[2]) * alpha,
          ]
          : [p.position[0], p.position[1], p.position[2]],
        yaw: interp ? lerpAngleDeg(p.yaw, next.yaw, alpha) : p.yaw,
        pitch: interp ? p.pitch + (next.pitch - p.pitch) * alpha : p.pitch,
        duck: interp ? p.duck + (next.duck - p.duck) * alpha : p.duck,
        health: p.health,
        weapon: p.weapon || null,
        hasC4: frameA.bomb?.carrier_id === p.id,
      });
    }

    for (const proj of frameA.projectiles) {
      if (!proj.active) continue;
      const flying = proj.phase === 'flying';
      const remaining = Math.max(0, proj.end_tick - tick) / Math.max(1, tickRate);
      const fadeAlpha = flying ? 1 : Math.min(1, Math.max(0.15, remaining / 1.2));
      if (proj.flames.length > 0) {
        for (const flame of proj.flames) {
          utilities.push({
            kind: 'molotov',
            position: [flame[0], flame[1], flame[2]],
            radius: 56,
            alpha: fadeAlpha,
            flying: false,
          });
        }
      } else {
        utilities.push({
          kind: proj.kind.toLowerCase(),
          position: [proj.position[0], proj.position[1], proj.position[2]],
          radius: proj.radius ?? (proj.kind.toLowerCase() === 'smoke' ? 144 : 72),
          alpha: fadeAlpha,
          flying,
        });
      }
    }

    if (frameA.bomb !== null) {
      bomb = {
        position: [frameA.bomb.position[0], frameA.bomb.position[1], frameA.bomb.position[2]],
        phase: frameA.bomb.state,
      };
    }
  }

  const heWindow = tickRate * 0.45;
  for (const he of heDetonations) {
    const dt = tick - he.tick;
    if (dt >= 0 && dt <= heWindow) {
      const progress = dt / heWindow;
      utilities.push({
        kind: 'hegrenade',
        position: [he.position[0], he.position[1], he.position[2]],
        radius: 35 + progress * 140,
        alpha: 1 - progress,
        flying: false,
      });
    }
  }

  const tracerWindow = tickRate * 0.18;
  for (const tr of bulletTraces) {
    const dt = tick - tr.tick;
    if (dt >= 0 && dt <= tracerWindow) {
      tracers.push({
        start: [tr.start[0], tr.start[1], tr.start[2]],
        end: [tr.end[0], tr.end[1], tr.end[2]],
        alpha: 1 - dt / tracerWindow,
      });
    }
  }

  const propStates: NativePropState[] = [];
  if (dynamicProps !== undefined) {
    for (const prop of dynamicProps) {
      let visible = true;
      let angles: readonly [number, number, number] = prop.spawn_angles;
      for (const st of prop.states) {
        if (st.tick <= tick) {
          visible = st.intact;
          angles = st.angles;
        } else {
          break;
        }
      }
      propStates.push({ entityIndex: prop.id, visible, angles });
    }
  }

  return {
    tick,
    tickRate,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
    cameraAspectRatio,
    cameraPose: sampleCameraAtTick(cameraSamples, tick),
    players,
    utilities,
    tracers,
    bomb,
    dynamicProps: propStates,
  };
}

export interface Scene3DViewProps {
  readonly mapName: string | null;
  readonly frames: readonly ReplayFrameRecord[];
  readonly bulletTraces: readonly ReplayBulletTrace[];
  readonly heDetonations: readonly ReplayHeDetonation[];
  readonly dynamicProps?: Scene3DState['dynamicProps'];
  readonly replayEvents?: PlayerReplayEvents | undefined;
  readonly rounds?: readonly TickRange[] | undefined;
  readonly tick: number;
  readonly readTick?: (() => number) | null;
  readonly playing?: boolean;
  readonly seekRevision?: number;
  readonly tickRate: number;
  readonly selectedPlayerId: string | null;
  readonly onSelectPlayer?: (playerId: string) => void;
  readonly cameraSamples?: readonly CameraSample[] | null;
  readonly cameraAspectRatio?: number | null;
  readonly cameraDiagnostics?: readonly CameraPoseDiagnostic[] | null;
  readonly showPlayers?: boolean;
  readonly showUtilities?: boolean;
  readonly showBomb?: boolean;
  readonly className?: string;
  readonly initialMode?: Scene3DMode;
  readonly onFramePresented?: (tick: number) => void;
  readonly showControls?: boolean;
  readonly showTopBar?: boolean;
  readonly mode?: Scene3DMode;
  readonly onModeChange?: (mode: Scene3DMode) => void;
  readonly cutaway?: boolean;
  readonly onCutawayChange?: (cutaway: boolean) => void;
  readonly resetToken?: number;
  readonly onRendererReadyChange?: (ready: boolean) => void;
  readonly presented?: boolean;
  readonly active?: boolean;
  readonly frameStyle?: CSSProperties | undefined;
}

export function Scene3DView({
  mapName,
  frames,
  heDetonations,
  bulletTraces,
  dynamicProps,
  tick,
  tickRate,
  selectedPlayerId,
  onSelectPlayer,
  cameraSamples = null,
  cameraAspectRatio = null,
  showPlayers = true,
  showUtilities = true,
  showBomb = true,
  className,
  initialMode = SCENE3D_MODES.free,
  readTick = null,
  onFramePresented,
  showControls = true,
  showTopBar,
  mode: controlledMode,
  onModeChange,
  cutaway: controlledCutaway,
  onCutawayChange,
  resetToken = 0,
  onRendererReadyChange,
  presented = true,
  active = true,
  frameStyle,
  playing = false,
  seekRevision = 0,
}: Scene3DViewProps) {
  const quality = useScene3DQuality();
  const [internalMode, setInternalMode] = useState<Scene3DMode>(initialMode);
  const [internalCutaway, setInternalCutaway] = useState(false);
  const mode = controlledMode ?? internalMode;
  const setMode = onModeChange ?? setInternalMode;
  const cutaway = controlledCutaway ?? internalCutaway;
  const setCutaway = onCutawayChange ?? setInternalCutaway;

  const viewportRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{ pointerId: number; button: number; x: number; y: number; moved: boolean } | null>(null);
  const pressedKeysRef = useRef<Set<string>>(new Set());

  const [mapLoad, setMapLoad] = useState<{
    readonly requestKey: string | null;
    readonly status: 'ready' | 'error';
    readonly error: string | null;
    readonly info: NativeRendererInfo | null;
  }>({ requestKey: null, status: 'ready', error: null, info: null });
  const [retryCounter, setRetryCounter] = useState(0);

  const api = getNativeScene3DApi();
  const visibleViewport = active && presented;
  const activeMapKey = api.available && mapName !== null ? `${mapName}#${retryCounter}` : null;
  const loadingMap = activeMapKey !== null && mapLoad.requestKey !== activeMapKey;
  const errorText = activeMapKey !== null && mapLoad.requestKey === activeMapKey ? mapLoad.error : null;
  const rendererInfo = activeMapKey !== null && mapLoad.requestKey === activeMapKey ? mapLoad.info : null;

  // Enable transparent WebView2 root punch-through while this native viewport is visible.
  useLayoutEffect(() => {
    if (!visibleViewport || !api.available) return;
    return acquireNativeViewportTransparency();
  }, [visibleViewport, api.available]);

  // Sync native viewport rectangle (physical pixels) on layout / resize / scroll.
  const syncViewportRect = useCallback(() => {
    if (!api.available) return;
    const el = viewportRef.current;
    const backdropRgba = readThemeBackdropRgba();
    if (!visibleViewport || el === null) {
      void api.setViewport({ x: 0, y: 0, width: 0, height: 0, visible: false, backdropRgba });
      return;
    }
    const r = el.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    void api.setViewport({
      x: Math.max(0, Math.round(r.left * dpr)),
      y: Math.max(0, Math.round(r.top * dpr)),
      width: Math.max(0, Math.round(r.width * dpr)),
      height: Math.max(0, Math.round(r.height * dpr)),
      visible: r.width >= 2 && r.height >= 2,
      backdropRgba,
    });
  }, [api, visibleViewport]);

  useLayoutEffect(() => {
    syncViewportRect();
    const el = viewportRef.current;
    if (el === null || !api.available) return;
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => syncViewportRect());
    ro?.observe(el);
    window.addEventListener('resize', syncViewportRect);
    window.addEventListener('scroll', syncViewportRect, true);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', syncViewportRect);
      window.removeEventListener('scroll', syncViewportRect, true);
      void api.setViewport({
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        visible: false,
        backdropRgba: readThemeBackdropRgba(),
      });
    };
  }, [api, syncViewportRect]);

  // Push render quality settings directly to Rust.
  useEffect(() => {
    if (!api.available) return;
    void api.setQuality(toNativeRenderQuality(quality));
  }, [api, quality]);

  // Load map directly inside Rust (zero binary transfer through WebView2).
  useEffect(() => {
    if (!api.available) {
      onRendererReadyChange?.(false);
      return;
    }
    if (mapName === null || activeMapKey === null) {
      void api.unloadMap();
      onRendererReadyChange?.(true);
      return;
    }
    let cancelled = false;
    onRendererReadyChange?.(false);
    void (async () => {
      try {
        await api.loadMap(mapName);
        if (cancelled) return;
        const info = await api.info().catch(() => null);
        if (cancelled) return;
        setMapLoad({ requestKey: activeMapKey, status: 'ready', error: null, info });
        onRendererReadyChange?.(true);
        syncViewportRect();
      } catch (err) {
        if (cancelled) return;
        setMapLoad({
          requestKey: activeMapKey,
          status: 'error',
          error: err instanceof Error ? err.message : String(err),
          info: null,
        });
        onRendererReadyChange?.(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [api, mapName, activeMapKey, onRendererReadyChange, syncViewportRect]);

  // Reset camera when parent bumps resetToken.
  useEffect(() => {
    if (resetToken <= 0 || !api.available) return;
    void api.cameraInput({ kind: 'reset' });
  }, [api, resetToken]);

  // Push per-frame replay snapshot (continuous rAF when playing or WASD flying; immediate on seek/props).
  const stateRef = useRef({
    frames,
    bulletTraces,
    heDetonations,
    dynamicProps,
    cameraSamples,
    cameraAspectRatio,
    tick,
    readTick,
    tickRate,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
    onFramePresented,
  });
  useLayoutEffect(() => {
    stateRef.current = {
      frames,
      bulletTraces,
      heDetonations,
      dynamicProps,
      cameraSamples,
      cameraAspectRatio,
      tick,
      readTick,
      tickRate,
      mode,
      selectedPlayerId,
      showPlayers,
      showUtilities,
      showBomb,
      cutaway,
      onFramePresented,
    };
  });

  const pushFrame = useCallback(
    (explicitTick?: number) => {
      const s = stateRef.current;
      const currentTick = explicitTick ?? s.readTick?.() ?? s.tick;
      if (!api.available) {
        s.onFramePresented?.(currentTick);
        return;
      }
      const snapshot = buildFrameSnapshot(
        s.frames,
        s.bulletTraces,
        s.heDetonations,
        s.dynamicProps,
        s.cameraSamples,
        s.cameraAspectRatio,
        currentTick,
        s.tickRate,
        s.mode,
        s.selectedPlayerId,
        s.showPlayers,
        s.showUtilities,
        s.showBomb,
        s.cutaway,
      );
      void api.setFrame(snapshot).then(() => {
        s.onFramePresented?.(currentTick);
      });
    },
    [api],
  );

  useEffect(() => {
    if (!active || loadingMap) return;
    pushFrame(tick);
  }, [
    active,
    loadingMap,
    pushFrame,
    tick,
    seekRevision,
    frames,
    bulletTraces,
    heDetonations,
    dynamicProps,
    cameraSamples,
    cameraAspectRatio,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
  ]);

  // Continuous rAF tick sync during playback and WASD flight.
  useEffect(() => {
    if (!active || !api.available) return;
    const keys = pressedKeysRef.current;
    let rafId = 0;
    let lastMs = performance.now();
    const step = (now: number) => {
      const dt = Math.min(0.1, Math.max(0.001, (now - lastMs) / 1000));
      lastMs = now;
      if (playing) {
        pushFrame();
      }
      if (keys.size > 0 && stateRef.current.mode === SCENE3D_MODES.free) {
        const forward = (keys.has('KeyW') ? 1 : 0) - (keys.has('KeyS') ? 1 : 0);
        const right = (keys.has('KeyD') ? 1 : 0) - (keys.has('KeyA') ? 1 : 0);
        const up = (keys.has('KeyE') || keys.has('Space') ? 1 : 0) - (keys.has('KeyQ') ? 1 : 0);
        if (forward !== 0 || right !== 0 || up !== 0) {
          void api.cameraInput({ kind: 'move', forward, right, up, dt });
        }
      }
      if (playing || keys.size > 0) {
        rafId = requestAnimationFrame(step);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return;
      if (['KeyW', 'KeyA', 'KeyS', 'KeyD', 'KeyQ', 'KeyE'].includes(event.code)) {
        const wasEmpty = keys.size === 0;
        keys.add(event.code);
        if (wasEmpty && !playing) {
          lastMs = performance.now();
          rafId = requestAnimationFrame(step);
        }
      }
    };
    const onKeyUp = (event: KeyboardEvent) => {
      keys.delete(event.code);
    };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    if (playing) {
      rafId = requestAnimationFrame(step);
    }
    return () => {
      cancelAnimationFrame(rafId);
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
      keys.clear();
    };
  }, [active, api, playing, pushFrame]);

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      pointerId: event.pointerId,
      button: event.button,
      x: event.clientX,
      y: event.clientY,
      moved: false,
    };
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId || !api.available) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (Math.abs(dx) > 2 || Math.abs(dy) > 2) drag.moved = true;
    drag.x = event.clientX;
    drag.y = event.clientY;
    if (drag.button === 2 || drag.button === 1 || event.shiftKey) {
      void api.cameraInput({ kind: 'pan', dx, dy });
    } else {
      void api.cameraInput({ kind: 'orbit', dx, dy });
    }
  };

  const handlePointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId) return;
    dragRef.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    if (!drag.moved && drag.button === 0 && onSelectPlayer !== undefined && api.available) {
      const rect = event.currentTarget.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        const u = (event.clientX - rect.left) / rect.width;
        const v = (event.clientY - rect.top) / rect.height;
        void api.pickPlayer(u, v).then((picked) => {
          if (picked !== null) onSelectPlayer(picked);
        });
      }
    }
  };

  const handleWheel = (event: ReactWheelEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    void api.cameraInput({ kind: 'zoom', delta: event.deltaY });
  };

  const renderTopBar = showTopBar ?? showControls;

  return (
    <div
      className={cn(
        'relative flex min-h-0 flex-1 flex-col overflow-hidden select-none',
        api.available && visibleViewport ? 'bg-transparent' : 'bg-media text-on-media',
        className,
      )}
      style={frameStyle}
      data-scene3d-root=""
      data-scene3d-native={api.available ? 'true' : 'false'}
    >
      {renderTopBar && (
        <div className="z-10 flex flex-none items-center justify-between gap-2 border-b border-divider bg-surface-chrome px-3 py-1.5 text-xs text-text">
          <div className="flex items-center gap-2">
            <NativeSelect
              size="sm"
              aria-label={t`3D 视角模式`}
              value={mode}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DMode(value)) {
                  setMode(value);
                  if (api.available) void api.cameraInput({ kind: 'setMode', mode: value });
                }
              }}
            >
              <option value="free"><Trans>自由视角</Trans></option>
              <option value="follow"><Trans>跟随视角</Trans></option>
              <option value="camera"><Trans>第一人称 / 运镜</Trans></option>
            </NativeSelect>
            <Checkbox checked={cutaway} onChange={setCutaway}>
              <Trans>切顶透视</Trans>
            </Checkbox>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => {
                if (api.available) void api.cameraInput({ kind: 'reset' });
              }}
            >
              <Trans>重置视角</Trans>
            </Button>
          </div>
          <div className="flex items-center gap-2">
            {rendererInfo !== null && (
              <span className="hidden text-[11px] text-neutral-500 xl:inline">
                {rendererInfo.backend} · {rendererInfo.adapterName}
              </span>
            )}
            <Scene3DQualityPopover />
          </div>
        </div>
      )}

      {/* Native Vulkan wgpu punch-through viewport surface */}
      <div
        ref={viewportRef}
        role={mode === SCENE3D_MODES.camera ? 'img' : 'application'}
        aria-label={t`3D 原生地图视图`}
        data-native-3d-viewport=""
        className={cn(
          'relative min-h-0 flex-1 outline-none',
          api.available && visibleViewport ? 'bg-transparent' : 'bg-media',
          mode !== SCENE3D_MODES.camera ? 'cursor-grab active:cursor-grabbing' : '',
        )}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onContextMenu={(event) => event.preventDefault()}
        onWheel={handleWheel}
      >
        {!api.available && (
          <div className="absolute inset-0 grid place-items-center bg-media p-6 text-center text-sm text-on-media">
            <p className="max-w-md rounded-md border border-media-divider bg-media/90 px-4 py-3">
              <Trans>原生 3D 视图需要在 Vibe CS 桌面端（Vulkan / DX12）中运行。</Trans>
            </p>
          </div>
        )}

        {api.available && loadingMap && (
          <div className="pointer-events-none absolute inset-0 grid place-items-center bg-media/85 p-4">
            <p
              role="status"
              aria-busy="true"
              className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media px-4 py-2 text-xs text-on-media"
            >
              <LoaderCircle className="size-3.5 animate-spin text-accent" aria-hidden="true" />
              <Trans>正在加载原生 3D 地图…</Trans>
            </p>
          </div>
        )}

        {api.available && errorText !== null && !loadingMap && (
          <div
            role="alert"
            className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-media/90 p-6 text-center text-sm text-on-media"
          >
            <p className="max-w-md">{errorText}</p>
            <Button
              size="sm"
              variant="media"
              onClick={() => setRetryCounter((n) => n + 1)}
            >
              <Trans>重试</Trans>
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}
