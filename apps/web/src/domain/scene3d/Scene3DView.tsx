import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react';

import { dataErrorMessage } from '../../data/errors';
import { useMapLightProbes, useMapScene } from '../../data/mapScene';
import type { MapScene } from '../../data/mapSceneBinary';
import { agentAssetKey, usePlayerAssets, type AgentAssetKey, type AgentNeed, type WeaponNeed } from '../../data/playerAssets';
import { useUtilitySprites } from '../../data/utilitySprites';
import { Button, Checkbox, NativeSelect, cn } from '../../design/primitives';
import type { CameraPoseDiagnostic, CameraSample, ReplayBulletTrace, ReplayFrameRecord, ReplayHeDetonation } from '../../shared/desktop/dto';
import { frameIndexAtTick, type TickRange } from '../map/replayModel';
import type { PlayerModels } from './playerFigures';
import {
  playerAssetNeeds,
  playerWeaponKey,
  viewmodelAppearanceStatus,
  viewmodelAssetNeeds,
  type ViewmodelAppearanceStatus,
} from './playerLooks';
import type { PlayerReplayEvents } from './playerPose';
import { Scene3DQualityPopover } from './Scene3DQualityPopover';
import type { Scene3DRenderer } from './Scene3DRenderer';
import { useScene3DQuality } from './scene3dQuality';
import type { Scene3DMode, Scene3DState } from './types';

const SCENE3D_MODES = {
  free: 'free',
  follow: 'follow',
  camera: 'camera',
} as const satisfies Record<Scene3DMode, Scene3DMode>;

function isScene3DMode(value: string): value is Scene3DMode {
  return value === SCENE3D_MODES.free || value === SCENE3D_MODES.follow || value === SCENE3D_MODES.camera;
}

const APPEARANCE_STATES = {
  ready: 'ready',
  pending: 'pending',
  stock: 'stock',
  unavailable: 'unavailable',
} as const satisfies Record<ViewmodelAppearanceStatus['state'], ViewmodelAppearanceStatus['state']>;

const SCENE3D_VIEW_CONFIG = {
  firstPersonWeaponRole: 'firstperson',
  canvasRole: {
    camera: 'img',
    interactive: 'application',
  },
} as const;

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

export function Scene3DView({ mapName, frames, heDetonations, bulletTraces, dynamicProps, replayEvents, rounds, tick, tickRate, selectedPlayerId, onSelectPlayer,
  cameraSamples = null, cameraAspectRatio = null, cameraDiagnostics = null, showPlayers = true, showUtilities = true, showBomb = true, className, initialMode = SCENE3D_MODES.free, readTick = null,
  onFramePresented, showControls = true, showTopBar, mode: controlledMode, onModeChange, cutaway: controlledCutaway, onCutawayChange, resetToken = 0, onRendererReadyChange,
  presented = true, active = true, frameStyle, playing = false, seekRevision = 0,
}: Scene3DViewProps) {
  const mapScene = useMapScene(mapName);
  const quality = useScene3DQuality();
  const [internalMode, setInternalMode] = useState<Scene3DMode>(initialMode);
  const [internalCutaway, setInternalCutaway] = useState(false);
  const mode = controlledMode ?? internalMode;
  const setMode = onModeChange ?? setInternalMode;
  const cutaway = controlledCutaway ?? internalCutaway;
  const setCutaway = onCutawayChange ?? setInternalCutaway;
  const isCameraMode = mode === SCENE3D_MODES.camera;
  const povId = isCameraMode && cameraSamples === null && showPlayers ? selectedPlayerId : null;
  // Every agent and weapon of the whole replay, so that nothing pops in during playback.
  const playerNeeds = useMemo(() => playerAssetNeeds(frames), [frames]);
  const playerAssets = usePlayerAssets(playerNeeds);
  const povNeeds = useMemo(() => {
    if (povId === null) return null;
    const appearances = new Map<AgentAssetKey, AgentNeed>();
    const weapons = new Map<string | null, WeaponNeed>();
    for (const frame of frames) {
      const player = frame.players.find((entry) => entry.id === povId && entry.alive);
      if (player === undefined) continue;
      const need = viewmodelAssetNeeds(player);
      for (const appearance of need.appearances ?? []) appearances.set(agentAssetKey(appearance), appearance);
      for (const weapon of need.weapons) weapons.set(playerWeaponKey(player, SCENE3D_VIEW_CONFIG.firstPersonWeaponRole), weapon);
    }
    return { characters: [], appearances: [...appearances.values()], weapons: [...weapons.values()] };
  }, [frames, povId]);
  const povAssets = usePlayerAssets(povNeeds);
  const lightMapName = showUtilities && playerNeeds.smokeLighting && mapScene.data?.hasLightProbes ? mapName : null;
  const probeQuery = useMapLightProbes(lightMapName);
  const lightProbes = probeQuery.data ?? null;
  const mapAssetsPending = (mapName !== null && mapScene.isPending) || (lightMapName !== null && probeQuery.isPending);
  const needsSprites = showUtilities && (playerNeeds.utilitySprites || heDetonations.length > 0);
  const spriteQuery = useUtilitySprites(needsSprites);
  const utilitySprites = needsSprites ? spriteQuery.data ?? null : null;
  const spritesPending = needsSprites && spriteQuery.isPending;
  const { settled: playersSettled, kit, agents, weapons } = playerAssets;
  // Undefined while loading: the renderer keeps drawing with what it has, such as the previous round's models.
  const playerModels = useMemo((): PlayerModels | null | undefined => {
    if (!playersSettled) return undefined;
    if (kit === null) return null;
    return povNeeds === null ? { kit, agents, weapons } : {
      kit, agents: new Map([...agents, ...povAssets.agents]), weapons: new Map([...weapons, ...povAssets.weapons]),
    };
  }, [playersSettled, kit, agents, weapons, povNeeds, povAssets.agents, povAssets.weapons]);
  const playersMissing = playerAssets.unavailable || [...agents.values()].includes(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const controller = useRef<Scene3DRenderer | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [rendererError, setRendererError] = useState<string | null>(null);
  const [rendererReady, setRendererReady] = useState(false);
  /** The scene arrived, but this GPU cannot draw it. */
  const [mapUnsupported, setMapUnsupported] = useState(false);
  const strictPresentation = isCameraMode && !showControls && onFramePresented !== undefined;
  const observed = povId === null ? undefined : frames[frameIndexAtTick(frames, tick)]?.players.find((player) => player.id === povId && player.alive);
  const appearance = observed === undefined ? null : viewmodelAppearanceStatus(povAssets, observed);
  const povPending = appearance?.state === APPEARANCE_STATES.pending;
  const povUnavailable = appearance?.state === APPEARANCE_STATES.unavailable;
  const assetsPending = mapAssetsPending || !playersSettled || spritesPending || povPending;
  const assetError = !strictPresentation ? null
    : mapScene.isError || mapUnsupported ? t`地图资源不可用，无法预演此片段。`
    : lightMapName !== null && probeQuery.isError ? t`地图光照资源不可用，无法预演此片段。`
    : needsSprites && spriteQuery.isError ? t`道具特效资源不可用，无法预演此片段。`
    : povUnavailable ? t`第一人称模型不可用，无法预演此片段。`
    : showPlayers && playersMissing ? t`选手模型不可用，无法预演此片段。` : null;
  const presentationHeld = !active || (strictPresentation && (assetsPending || assetError !== null));
  const readyCallback = useRef(onRendererReadyChange);
  const inputs = useRef<Scene3DState>({ frames, heDetonations, bulletTraces, dynamicProps, replayEvents, rounds, tick, readTick, tickRate, playing, seekRevision, selectedPlayerId, mode, cameraSamples, cameraAspectRatio, cameraDiagnostics, showPlayers, showUtilities, showBomb, cutaway });
  const map = useRef<MapScene | null>(mapScene.isError ? null : mapScene.data ?? null);
  const select = useRef(onSelectPlayer);
  const presentedCallback = useRef(onFramePresented);
  const gate = useRef({ strictPresentation, presentationHeld, assetsPending });
  const unsupported = useRef(false);
  const exposureRevision = useRef(0);
  const models = useRef(playerModels ?? null);
  const sprites = useRef(utilitySprites);
  const probes = useRef(lightProbes);
  const qualityRef = useRef(quality);

  useLayoutEffect(() => {
    qualityRef.current = quality;
    controller.current?.setQuality(quality);
  }, [quality]);

  useLayoutEffect(() => {
    select.current = onSelectPlayer;
    presentedCallback.current = onFramePresented;
    readyCallback.current = onRendererReadyChange;
    gate.current = { strictPresentation, presentationHeld, assetsPending };
    controller.current?.setPresentationHeld(presentationHeld);
  }, [onSelectPlayer, onFramePresented, onRendererReadyChange, strictPresentation, presentationHeld, assetsPending]);
  // Use the renderer's existing shot-boundary input for material changes at a
  // paused tick as well as explicit transport seeks. Optional late weapons
  // and new probe/sprite bindings can all change the next exposure meter.
  useLayoutEffect(() => {
    exposureRevision.current += 1;
  }, [seekRevision, playerModels, lightProbes, utilitySprites, showPlayers, showUtilities, showBomb]);
  useLayoutEffect(() => {
    inputs.current = { frames, heDetonations, bulletTraces, dynamicProps, replayEvents, rounds, tick, readTick, tickRate, playing, seekRevision: exposureRevision.current, selectedPlayerId, mode, cameraSamples, cameraAspectRatio, cameraDiagnostics, showPlayers, showUtilities, showBomb, cutaway };
    controller.current?.setState(inputs.current);
  }, [frames, heDetonations, bulletTraces, dynamicProps, replayEvents, rounds, tick, readTick, tickRate, playing, seekRevision, selectedPlayerId, mode, cameraSamples, cameraAspectRatio, cameraDiagnostics, showPlayers, showUtilities, showBomb, cutaway, playerModels, lightProbes, utilitySprites]);
  useLayoutEffect(() => {
    if (playerModels === undefined) return;
    models.current = playerModels;
    controller.current?.setPlayerModels(playerModels);
  }, [playerModels]);
  useLayoutEffect(() => {
    sprites.current = utilitySprites;
    controller.current?.setUtilitySprites(utilitySprites);
  }, [utilitySprites]);
  useLayoutEffect(() => {
    map.current = mapScene.isError ? null : mapScene.data ?? null;
    unsupported.current = controller.current?.setMap(map.current) === false;
    setMapUnsupported(unsupported.current);
  }, [mapScene.data, mapScene.isError]);
  useLayoutEffect(() => {
    probes.current = lightProbes;
    controller.current?.setLightProbes(lightProbes);
  }, [lightProbes, mapScene.data, mapScene.isError]);

  useEffect(() => {
    if (resetToken > 0) controller.current?.resetView();
  }, [resetToken]);

  useEffect(() => {
    readyCallback.current?.(rendererReady);
  }, [rendererReady]);

  useEffect(() => {
    const element = canvas.current;
    if (element === null) return undefined;
    let disposed = false;
    let instance: Scene3DRenderer | null = null;
    setRendererReady(false);
    setRendererError(null);
    // This is the only value import of the renderer/Three graph in the UI.
    void (async () => {
      const { Scene3DRenderer: Renderer } = await import('./Scene3DRenderer');
      if (disposed) return;
      instance = new Renderer(element, (playerId) => select.current?.(playerId), () => {
        if (!disposed) setRendererError(t`3D 渲染已中断，请重新加载视图。`);
      }, (presentedTick) => {
        const current = gate.current;
        if (!disposed && !current.presentationHeld && !current.assetsPending
          && !(current.strictPresentation && unsupported.current)) presentedCallback.current?.(presentedTick);
      });
      await instance.init();
      if (disposed) {
        instance.dispose();
        instance = null;
        return;
      }
      instance.setQuality(qualityRef.current);
      instance.setState(inputs.current);
      instance.setPlayerModels(models.current);
      instance.setUtilitySprites(sprites.current);
      // oxlint-disable-next-line typescript/no-unnecessary-boolean-literal-compare -- only an explicit false marks a map unsupported; the interaction test doubles of setMap return undefined
      unsupported.current = instance.setMap(map.current) === false;
      setMapUnsupported(unsupported.current);
      instance.setLightProbes(probes.current);
      instance.setPresentationHeld(gate.current.presentationHeld || (gate.current.strictPresentation && unsupported.current));
      controller.current = instance;
      setRendererReady(true);
    })().catch(() => {
      instance?.dispose();
      if (controller.current === instance) controller.current = null;
      instance = null;
      if (!disposed) setRendererError(t`无法启动 3D 渲染。请检查显卡驱动或重新加载视图。`);
    });
    return () => {
      disposed = true;
      instance?.dispose();
      if (controller.current === instance) controller.current = null;
    };
  }, [attempt]);

  const hasTarget = frames[frameIndexAtTick(frames, tick)]?.players.some((player) => player.id === selectedPlayerId) === true;
  const hasCamera = cameraSamples !== null && cameraSamples.length > 0;
  const missingPose = rendererReady && isCameraMode && !hasTarget && !hasCamera;
  const renderTopBar = showTopBar ?? showControls;
  const playersUnavailable = <Trans>选手模型不可用，当前仅显示位置与朝向。</Trans>;
  const playersLoading = <Trans>正在加载选手模型…</Trans>;
  const povStatus = appearance?.state === APPEARANCE_STATES.stock ? <Trans>武器外观加载失败，正在显示原版武器。</Trans>
    : povUnavailable ? <Trans>第一人称模型不可用。</Trans> : null;
  const povErrors = appearance !== null && 'errors' in appearance
    ? [...new Set(appearance.errors.map(dataErrorMessage).filter((message) => message !== null))] : [];
  const povDetails = povErrors.length === 0 ? null : (
    <details className="mt-0.5">
      <summary className="cursor-pointer"><Trans>查看原因</Trans></summary>
      {povErrors.map((message) => <p key={message} className="break-words">{message}</p>)}
    </details>
  );
  // Without the status bar below, a first scene build would otherwise be a
  // silent blank stage for up to a minute or more.
  const waiting = !rendererReady ? <Trans>正在启动 3D 视图…</Trans>
    : !showControls && mapAssetsPending ? <Trans>正在加载地图…</Trans>
      : !showControls && !playersSettled ? playersLoading
        : spritesPending ? <Trans>正在加载道具特效…</Trans>
          : povPending ? <Trans>正在加载第一人称模型…</Trans> : null;
  return (
    <section className={cn('flex min-h-0 min-w-0 flex-col text-on-media', presented ? 'bg-media' : 'bg-transparent', className)} aria-label={t`3D 回放`} aria-hidden={!presented && !active}>
      {renderTopBar && <div className="flex flex-wrap items-center gap-2 border-b border-media-divider bg-surface-chrome px-3 py-2 text-text">
        <span className="mr-auto text-xs text-neutral-600" title={t`烟雾与火焰根据回放和地图光照重建。雾、光束、部分悬挂电线和植被动画仍与游戏画面有差异。`}><Trans>近似画面</Trans></span>
        <NativeSelect
          size="sm"
          className="w-auto min-w-0"
          aria-label={t`3D 视角`}
          value={mode}
          onChange={(event) => {
            const nextMode = event.currentTarget.value;
            if (isScene3DMode(nextMode)) setMode(nextMode);
          }}
        >
          <option value={SCENE3D_MODES.free}><Trans>自由视角</Trans></option>
          <option value={SCENE3D_MODES.follow} disabled={!hasTarget}><Trans>跟随选手</Trans></option>
          <option value={SCENE3D_MODES.camera} disabled={!hasTarget && !hasCamera}>{hasCamera ? t`机位视角` : t`第一人称视角`}</option>
        </NativeSelect>
        {!isCameraMode && (
          <Checkbox size="sm" checked={cutaway} disabled={!hasTarget} onChange={setCutaway}><Trans>隐藏屋顶</Trans></Checkbox>
        )}
        {!isCameraMode && <Button size="sm" variant="ghost" disabled={!rendererReady} onClick={() => controller.current?.resetView()}><Trans>复位视角</Trans></Button>}
        <Scene3DQualityPopover />
      </div>}
      <div className="relative min-h-0 flex-1 overflow-hidden">
        <canvas key={attempt} ref={canvas} className={cn('absolute inset-0 size-full touch-none object-contain outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent', !presented && 'pointer-events-none opacity-0')}
          style={{ ...frameStyle, ...(!presented ? { opacity: 0 } : {}) }}
          aria-hidden={!presented} tabIndex={isCameraMode || !presented ? -1 : 0}
          role={isCameraMode ? SCENE3D_VIEW_CONFIG.canvasRole.camera : SCENE3D_VIEW_CONFIG.canvasRole.interactive}
          aria-label={isCameraMode ? hasCamera ? t`机位视角` : t`第一人称视角` : t`3D 地图：拖动旋转，右键平移，滚轮缩放；方向键可平移。`} data-scene3d-canvas />
        {active && (rendererError !== null ? (
          <div className="absolute inset-x-3 top-1/2 flex -translate-y-1/2 flex-col items-center justify-center gap-3 rounded bg-media/90 p-4 text-center text-sm">
            <p role="alert">{rendererError}</p>
            <Button variant="secondary" onClick={() => setAttempt((value) => value + 1)}><Trans>重新加载 3D</Trans></Button>
          </div>
        ) : assetError !== null ? (
          <div className="absolute inset-x-3 top-1/2 -translate-y-1/2 rounded bg-media/90 p-4 text-center text-sm">
            <p role="alert">{assetError}</p>
            {povUnavailable && povDetails}
          </div>
        ) : missingPose ? (
          <p role="alert" className="absolute inset-x-3 top-1/2 -translate-y-1/2 rounded bg-media/90 p-4 text-center text-sm"><Trans>当前时刻缺少选手位置，无法预演第一人称画面。</Trans></p>
        ) : waiting !== null ? (
          <div className="absolute inset-0 grid place-items-center p-4">
            <p role="status" aria-busy="true" className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3.5 py-2 text-xs text-on-media">
              <LoaderCircle className="size-3.5 animate-spin text-accent" aria-hidden="true" />
              {waiting}
            </p>
          </div>
        ) : null)}
        {presented && rendererReady && (povStatus !== null && assetError === null
          || !showControls && (mapScene.isError || mapUnsupported || mapName === null || playersMissing)) && (
          <div className="absolute bottom-2 left-2 right-2 flex flex-col gap-1 text-xs text-text">
            {!showControls && (mapScene.isError || mapUnsupported || mapName === null) && <p className="rounded bg-surface-chrome px-2 py-1"><Trans>地图暂不可用，当前仅显示选手与镜头。</Trans></p>}
            {!showControls && playersMissing && <p role="status" className="rounded bg-surface-chrome px-2 py-1">{playersUnavailable}</p>}
            {povStatus !== null && assetError === null && (
              <div className="self-start rounded bg-surface-chrome px-2 py-1">
                <p role="status">{povStatus}</p>
                {povDetails}
              </div>
            )}
          </div>
        )}
      </div>
      {showControls && (frames.length === 0 || mapScene.isFetching || mapScene.data === undefined || mapScene.isError || mapUnsupported || !playersSettled || playersMissing || (hasCamera && !isCameraMode)) && <div className="flex flex-col gap-1 border-t border-media-divider px-3 py-2 text-xs leading-5 text-on-media-muted">
        {frames.length === 0 && <p role="status"><Trans>没有可用的选手位置数据。</Trans></p>}
        {mapScene.isFetching && mapName !== null ? (
          <p role="status" aria-busy="true" className="inline-flex items-center gap-1.5">
            <LoaderCircle className="size-3 animate-spin" aria-hidden="true" />
            <Trans>正在加载地图…</Trans>
          </p>
        ) : mapScene.data === undefined || mapScene.isError || mapUnsupported ? (
          <div className="flex items-start gap-2">
            <p className="min-w-0 flex-1"><Trans>地图暂不可用，当前仅显示选手与镜头。</Trans></p>
            {mapName !== null && !mapUnsupported && (
              <Button
                size="xs"
                variant="media"
                className="shrink-0"
                onClick={() => void mapScene.refetch()}
              >
                <Trans>重试</Trans>
              </Button>
            )}
          </div>
        ) : null}
        {mapScene.isError && <details><summary className="cursor-pointer"><Trans>查看原因</Trans></summary><p className="break-words">{dataErrorMessage(mapScene.error)}</p></details>}
        {!playersSettled && (
          <p role="status" aria-busy="true" className="inline-flex items-center gap-1.5">
            <LoaderCircle className="size-3 animate-spin" aria-hidden="true" />
            {playersLoading}
          </p>
        )}
        {playersMissing && <p role="status">{playersUnavailable}</p>}
        {hasCamera && !isCameraMode && <p><Trans>红色路径标出了需要检查的镜头位置。</Trans></p>}
      </div>}
    </section>
  );
}
