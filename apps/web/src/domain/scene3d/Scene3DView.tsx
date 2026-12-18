import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import { useState, type CSSProperties } from 'react';

import { Button, Checkbox, NativeSelect, cn } from '../../design/primitives';
import type {
  CameraPoseDiagnostic,
  CameraSample,
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
} from '../../shared/desktop/dto';
import { frameIndexAtTick, type TickRange } from '../map/replayModel';
import type { FreeCameraControl, FreeCameraKey } from './freeCamera';
import { FreeCameraOverlay } from './FreeCameraOverlay';
import { getNativeScene3DApi, type ReplayShot, type ReplaySourceRef } from './nativeScene3d';
import { Scene3DQualityPopover } from './Scene3DQualityPopover';
import { useScene3DQuality } from './scene3dQuality';
import { isScene3DMode, SCENE3D_MODES } from './scene3dView/cameraMath';
import { useNativeScene3DViewport } from './scene3dView/useNativeScene3DViewport';
import { useViewportInputHandlers } from './scene3dView/useViewportInputHandlers';
import type { PlayerReplayEvents, Scene3DMode, Scene3DState } from './types';

const NO_RECORDS: readonly never[] = [];

export interface Scene3DViewProps {
  readonly onObserverPose?: ((pose: FreeCameraKey | null) => void) | undefined;
  readonly freeCamera?: FreeCameraControl | undefined;
  readonly mapName: string | null;
  readonly replaySource?: ReplaySourceRef | null;
  readonly playbackRate?: number;
  readonly frames?: readonly ReplayFrameRecord[];
  readonly bulletTraces?: readonly ReplayBulletTrace[];
  readonly heDetonations?: readonly ReplayHeDetonation[];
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
  readonly shot?: ReplayShot;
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
  replaySource = null,
  playbackRate = 1,
  onObserverPose,
  frames = NO_RECORDS,
  heDetonations = NO_RECORDS,
  bulletTraces = NO_RECORDS,
  dynamicProps,
  replayEvents,
  rounds,
  tick,
  tickRate,
  selectedPlayerId,
  onSelectPlayer,
  cameraSamples = null,
  cameraAspectRatio = null,
  shot,
  cameraDiagnostics = null,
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
  freeCamera,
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

  const api = getNativeScene3DApi();
  const isCameraMode = mode === SCENE3D_MODES.camera;
  const hasTarget = replaySource?.kind === 'run'
    ? selectedPlayerId !== null
    : frames[frameIndexAtTick(frames, tick)]?.players.some((player) => player.id === selectedPlayerId) === true;
  const hasCamera = cameraSamples !== null && cameraSamples.length > 0;
  const {
    viewportId,
    viewportRef,
    canvasRef,
    pressedKeysRef,
    wakeFlyLoopRef,
    shouldRender,
    nativeReplay,
    loadingMap,
    errorText,
    rendererInfo,
    requestRender,
    retryMapLoad,
  } = useNativeScene3DViewport({
    api,
    quality,
    mapName,
    replaySource,
    playbackRate,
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
    shot,
    livePose: freeCamera?.previewing ? freeCamera.pose : undefined,
    onObserverPose,
    cameraDiagnostics,
    showPlayers,
    showUtilities,
    showBomb,
    mode,
    cutaway,
    resetToken,
    active,
    // A native child window would obscure the interactive camera overlay.
    surfaceVisible: !freeCamera && presented && !(isCameraMode && !hasTarget && !hasCamera),
    onFramePresented,
    onRendererReadyChange,
  });

  const {
    handleViewportKeyDown,
    handleViewportKeyUp,
    handleViewportBlur,
    handlePointerDown,
    handlePointerMove,
    handlePointerUp,
    handleWheel,
  } = useViewportInputHandlers({
    api,
    viewportId,
    mode,
    pressedKeysRef,
    wakeFlyLoopRef,
    onSelectPlayer,
    requestRender,
  });

  const missingPose = !loadingMap && errorText === null && isCameraMode && !hasTarget && !hasCamera;
  const renderTopBar = showTopBar ?? showControls;

  return (
    <div
      className={cn(
        'relative flex min-h-0 flex-1 flex-col overflow-hidden select-none text-on-media',
        presented ? 'bg-media' : 'bg-transparent',
        className,
      )}
      data-scene3d-root=""
      data-scene3d-viewport-id={viewportId}
      data-scene3d-native={api.available ? 'true' : 'false'}
      aria-hidden={!presented && !active}
    >
      {renderTopBar && (
        <div className="z-10 flex flex-none flex-wrap items-center justify-between gap-2 border-b border-divider bg-surface-chrome px-3 py-1.5 text-xs text-text">
          <div className="flex flex-wrap items-center gap-2">
            <NativeSelect
              size="sm"
              className="w-auto min-w-0"
              aria-label={t`3D 视角`}
              value={mode}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DMode(value)) {
                  setMode(value);
                  if (api.available && !nativeReplay) {
                    void api.cameraInput(viewportId, { kind: 'setMode', mode: value }).then(() => requestRender());
                  }
                }
              }}
            >
              <option value={SCENE3D_MODES.free}><Trans>自由视角</Trans></option>
              <option value={SCENE3D_MODES.follow} disabled={!hasTarget}><Trans>跟随选手</Trans></option>
              <option value={SCENE3D_MODES.camera} disabled={!hasTarget && !hasCamera}>
                {hasCamera ? t`机位视角` : t`第一人称视角`}
              </option>
            </NativeSelect>
            {!isCameraMode && (
              <Checkbox size="sm" checked={cutaway} disabled={!hasTarget} onChange={setCutaway}>
                <Trans>隐藏屋顶</Trans>
              </Checkbox>
            )}
            {!isCameraMode && (
              <Button
                variant="ghost"
                size="sm"
                disabled={loadingMap}
                onClick={() => {
                  if (api.available) {
                    void api.cameraInput(viewportId, { kind: 'reset' }).then(() => requestRender());
                  }
                }}
              >
                <Trans>复位视角</Trans>
              </Button>
            )}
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

      {/* Offscreen Vulkan wgpu frame presentation surface */}
      <div
        ref={viewportRef}
        tabIndex={isCameraMode || !presented ? -1 : 0}
        role={freeCamera ? 'group' : isCameraMode ? 'img' : 'application'}
        aria-label={isCameraMode ? (hasCamera ? t`机位视角` : t`第一人称视角`) : t`3D 原生地图视图`}
        data-native-3d-viewport={api.available && shouldRender ? 'visible' : 'hidden'}
        className={cn(
          'relative min-h-0 flex-1 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent',
          presented ? 'bg-media' : 'bg-transparent',
          !isCameraMode ? 'cursor-grab active:cursor-grabbing' : '',
        )}
        onKeyDown={handleViewportKeyDown}
        onKeyUp={handleViewportKeyUp}
        onBlur={handleViewportBlur}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onContextMenu={(event) => event.preventDefault()}
        onWheel={handleWheel}
      >
        <canvas
          ref={canvasRef}
          className={cn('block size-full', !presented && 'pointer-events-none opacity-0')}
          style={{ ...frameStyle, ...(!presented ? { opacity: 0 } : {}) }}
          aria-hidden="true"
          data-scene3d-canvas=""
        />
        {freeCamera && presented && api.available && <FreeCameraOverlay control={freeCamera} />}

        {!api.available && active && (
          <div className="absolute inset-0 grid place-items-center bg-media p-6 text-center text-sm text-on-media">
            <p className="max-w-md rounded-md border border-media-divider bg-media/90 px-4 py-3">
              <Trans>原生 3D 视图需要在 Vibe CS 桌面端（Vulkan / DX12）中运行。</Trans>
            </p>
          </div>
        )}

        {api.available && active && loadingMap && (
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

        {api.available && active && errorText !== null && !loadingMap && (
          <div
            role="alert"
            className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-media/90 p-6 text-center text-sm text-on-media"
          >
            <p className="max-w-md">{errorText}</p>
            <Button
              size="sm"
              variant="media"
              onClick={retryMapLoad}
            >
              <Trans>重试</Trans>
            </Button>
          </div>
        )}

        {api.available && active && missingPose && (
          <p
            role="alert"
            className="absolute inset-x-3 top-1/2 -translate-y-1/2 rounded bg-media/90 p-4 text-center text-sm"
          >
            <Trans>当前时刻缺少选手位置，无法预演第一人称画面。</Trans>
          </p>
        )}
      </div>

      {showControls && hasCamera && !isCameraMode && (
        <div className="border-t border-media-divider px-3 py-1.5 text-xs text-on-media-muted">
          <p><Trans>红色路径标出了需要检查的镜头位置。</Trans></p>
        </div>
      )}
    </div>
  );
}
