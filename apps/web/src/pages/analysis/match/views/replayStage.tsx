import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import type { ComponentProps } from 'react';

import { Alert, StatusDot } from '../../../../design/feedback';
import { Button } from '../../../../design/primitives';
import {
  HeatLegend,
  describeEngagement,
  type Engagement,
  type HeatDistribution,
} from '../../../../domain/map';
import { ReplayCanvas, type ReplayLayerVisibility } from '../../../../domain/map/ReplayCanvas';
import type { ReplaySlice } from '../../../../domain/map/replayModel';
import type { ReplaySourceRef } from '../../../../domain/scene3d/nativeScene3d';
import { Scene3DView } from '../../../../domain/scene3d/Scene3DView';
import type { Scene3DMode } from '../../../../domain/scene3d/types';
import type { MatchViewProps } from '../viewContract';
import { LayerHeading } from './replayToolbar';

const EMPTY_SCENE_REPLAY = { frames: [], heDetonations: [], bulletTraces: [] } as const;

export interface ReplayStageProps {
  readonly show3D: boolean;
  readonly layers: ReplayLayerVisibility;
  readonly heatError: string | null;
  readonly onRetryHeat: () => void;
  readonly radarPending: boolean;
  readonly overviewTransform: ComponentProps<typeof ReplayCanvas>['overviewTransform'];
  readonly radarSrc: string | null;
  readonly mapName: string | null;
  readonly label: string;
  readonly status: 'loading' | 'empty' | 'ready';
  readonly markers: ComponentProps<typeof ReplayCanvas>['markers'];
  readonly projectiles: ComponentProps<typeof ReplayCanvas>['projectiles'];
  readonly projectileTrails: ComponentProps<typeof ReplayCanvas>['projectileTrails'];
  readonly seconds: number;
  readonly bomb: ComponentProps<typeof ReplayCanvas>['bomb'];
  readonly focusBounds: ComponentProps<typeof ReplayCanvas>['focusBounds'];
  readonly paths: ComponentProps<typeof ReplayCanvas>['paths'];
  readonly engagements: ComponentProps<typeof ReplayCanvas>['engagements'];
  readonly distribution: HeatDistribution;
  readonly effectivePlayerId: string | null;
  readonly onTogglePlayer: (playerId: string) => void;
  readonly context: MatchViewProps['context'];
  readonly onSelectEngagement: (engagementId: string) => void;
  readonly replayError: string | null;
  readonly onRetryReplay: () => void;
  readonly onShowFullMatch: () => void;
  readonly selectedDuel: Engagement | null;
  readonly sceneSlice: ReplaySlice | null;
  readonly replaySource: ReplaySourceRef | null;
  readonly sceneRounds: ComponentProps<typeof Scene3DView>['rounds'];
  readonly effectiveTick: number | null;
  readonly readLiveTick: () => number;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly seekRevision: number;
  readonly sceneMode: Scene3DMode;
  readonly onSceneModeChange: (mode: Scene3DMode) => void;
  readonly sceneCutaway: boolean;
  readonly onSceneCutawayChange: (cutaway: boolean) => void;
  readonly sceneResetToken: number;
  readonly onSceneRendererReadyChange: (ready: boolean) => void;
}

export function ReplayStage({
  show3D,
  layers,
  heatError,
  onRetryHeat,
  radarPending,
  overviewTransform,
  radarSrc,
  mapName,
  label,
  status,
  markers,
  projectiles,
  projectileTrails,
  seconds,
  bomb,
  focusBounds,
  paths,
  engagements,
  distribution,
  effectivePlayerId,
  onTogglePlayer,
  context,
  onSelectEngagement,
  replayError,
  onRetryReplay,
  onShowFullMatch,
  selectedDuel,
  sceneSlice,
  replaySource,
  sceneRounds,
  effectiveTick,
  readLiveTick,
  playing,
  playbackRate,
  seekRevision,
  sceneMode,
  onSceneModeChange,
  sceneCutaway,
  onSceneCutawayChange,
  sceneResetToken,
  onSceneRendererReadyChange,
}: ReplayStageProps) {
  const sceneReplay = sceneSlice ?? EMPTY_SCENE_REPLAY;

  return (
    <>
      {!show3D && layers.heat && heatError !== null ? (
        <div className="m-3.5 mb-0">
          <Alert
            variant="danger"
            action={{ label: <Trans>重试</Trans>, onAction: onRetryHeat }}
          >
            <Trans>热力数据没能读出来：{heatError}</Trans>
          </Alert>
        </div>
      ) : null}
      {!show3D && !radarPending && overviewTransform === undefined ? (
        <div
          role="status"
          className="m-3.5 mb-0 flex items-start gap-2.5 rounded-md border border-warn-border bg-warn-surface px-3 py-2 text-sm leading-normal text-warn-text"
        >
          <StatusDot status="warn" className="mt-1" />
          <Trans>
            地图底图不可用，当前仅显示选手之间的相对位置。
          </Trans>
        </div>
      ) : null}
      <div className="relative flex min-h-0 min-w-0 flex-1">
        <div className="flex min-h-0 min-w-0 flex-1 overflow-auto overscroll-contain">
          {!show3D && <ReplayCanvas
            className="flex-1"
            mapName={mapName ?? ''}
            overviewTransform={overviewTransform}
            basemap={radarSrc === null ? undefined : (
              <img src={radarSrc} alt="" className="size-full object-fill opacity-35" data-replay-basemap />
            )}
            label={label}
            status={status}
            layers={layers}
            markers={markers}
            projectiles={projectiles}
            projectileTrails={projectileTrails}
            seconds={seconds}
            bomb={bomb}
            focusBounds={focusBounds}
            paths={paths}
            engagements={engagements}
            distribution={distribution}
            selectedPlayerId={effectivePlayerId}
            onSelectPlayer={onTogglePlayer}
            selectedEngagementId={context.evidence}
            onSelectEngagement={onSelectEngagement}
            {...(context.round === null
              ? {}
              : { heatSubject: t`第 ${context.round} 回合的位置事件` })}
            {...(replayError === null
              ? {}
              : { error: { message: <Trans>读不到这场比赛的回放：{replayError}</Trans>, onRetry: onRetryReplay } })}
            emptyDescription={
              context.round === null ? (
                <Trans>这场比赛还没有可用的回放帧。</Trans>
              ) : (
                <Trans>第 {context.round} 回合落在回放流的范围之外。</Trans>
              )
            }
            emptyActions={
              context.round === null ? null : (
                <Button variant="secondary" onClick={onShowFullMatch}>
                  <Trans>看整场</Trans>
                </Button>
              )
            }
            {...(selectedDuel === null ? {} : { selectionSummary: describeEngagement(selectedDuel) })}
          />}
          {show3D && (
            replayError !== null ? (
              <div data-replay-3d-error="" className="flex flex-1 items-center justify-center p-6">
                <Alert
                  variant="danger"
                  action={{ label: <Trans>重试</Trans>, onAction: onRetryReplay }}
                >
                  <Trans>读不到这场比赛的回放：{replayError}</Trans>
                </Alert>
              </div>
            ) : status === 'loading' ? (
              <div data-replay-3d-loading="" className="grid min-h-0 flex-1 place-items-center bg-media p-6 text-on-media">
                <p role="status" aria-busy="true" className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3.5 py-2 text-xs text-on-media">
                  <LoaderCircle className="size-3.5 animate-spin text-accent" aria-hidden="true" />
                  <Trans>正在加载回放数据</Trans>
                </p>
              </div>
            ) : (
              <Scene3DView
                className="min-h-0 flex-1"
                mapName={mapName}
                replaySource={replaySource}
                playbackRate={playbackRate}
                frames={sceneReplay.frames}
                heDetonations={sceneReplay.heDetonations}
                bulletTraces={sceneReplay.bulletTraces}
                dynamicProps={sceneSlice?.dynamicProps}
                replayEvents={sceneSlice ?? undefined}
                rounds={sceneRounds}
                tick={effectiveTick ?? 0}
                readTick={readLiveTick}
                playing={playing} seekRevision={seekRevision}
                tickRate={sceneSlice?.tickRate ?? 64}
                selectedPlayerId={effectivePlayerId}
                onSelectPlayer={onTogglePlayer}
                showPlayers={layers.players}
                showUtilities={layers.utilities}
                showBomb={layers.bomb}
                showTopBar={false}
                mode={sceneMode}
                onModeChange={onSceneModeChange}
                cutaway={sceneCutaway}
                onCutawayChange={onSceneCutawayChange}
                resetToken={sceneResetToken}
                onRendererReadyChange={onSceneRendererReadyChange}
              />
            )
          )}
        </div>
        {/* The heat key rides on the canvas, not in the 图层 panel: it is read
            while the map is clicked and the replay plays, and the panel closes
            on the first press outside it. Absolute, so switching heat on does
            not resize the map; inert to the pointer, so the markers under its
            corner stay clickable. */}
        {!show3D && layers.heat && distribution.bins.length > 0 ? (
          <section
            data-replay-heat-key=""
            className="pointer-events-none absolute right-3 top-3 w-[var(--w-subnav)] rounded-md border border-divider bg-bg p-3 shadow-[var(--shadow-md)]"
          >
            <LayerHeading>
              <Trans>热力图图例</Trans>
            </LayerHeading>
            <HeatLegend
              distribution={distribution}
              caption={
                context.round === null ? (
                  <Trans>当前统计：这场比赛的全部位置事件。</Trans>
                ) : (
                  <Trans>当前统计：第 {context.round} 回合的位置事件。</Trans>
                )
              }
            />
          </section>
        ) : null}
      </div>
    </>
  );
}
