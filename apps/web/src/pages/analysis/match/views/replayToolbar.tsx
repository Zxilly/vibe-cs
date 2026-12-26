import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronDown, Layers, PanelRightClose, PanelRightOpen } from 'lucide-react';
import type { Dispatch, ReactNode, SetStateAction } from 'react';

import { Popover } from '../../../../design/feedback';
import { Button, Checkbox, NativeSelect, Seg } from '../../../../design/primitives';
import type { ReplayLayerVisibility } from '../../../../domain/map/ReplayCanvas';
import { Scene3DQualityPopover } from '../../../../domain/scene3d/Scene3DQualityPopover';
import type { Scene3DMode } from '../../../../domain/scene3d/types';
import type { AnalysisWorkspace, PlayerAnalysis } from '../../../../shared/desktop/viewModels';
import type { MatchViewProps } from '../viewContract';

export function LayerHeading({ children }: { readonly children: ReactNode }) {
  return <h2 className="mb-2.5 font-heading text-xs tracking-caps text-neutral-600">{children}</h2>;
}

export type ReplayLayers = Omit<ReplayLayerVisibility, 'paths'> & {
  readonly paths: 'off' | 'selected' | 'all';
};

function FloorLabel({ floor }: { readonly floor: number }) {
  if (floor === 0) return <Trans>地面</Trans>;
  if (floor === 1) return <Trans>高层</Trans>;
  return <Trans>第 {floor} 层</Trans>;
}

export interface ReplayToolbarProps {
  readonly show3D: boolean;
  readonly onShow3DChange: (show3D: boolean) => void;
  readonly round: number | null;
  readonly orderedRounds: AnalysisWorkspace['rounds'];
  readonly players: readonly PlayerAnalysis[];
  readonly effectivePlayerId: string | null;
  readonly onSelectRound: (round: number | null) => void;
  readonly onSelectPlayer: (playerId: string | null) => void;
  readonly layers: ReplayLayers;
  readonly setLayers: Dispatch<SetStateAction<ReplayLayers>>;
  readonly floors: readonly number[];
  readonly floor: number | null;
  readonly onFloorChange: (floor: number | null) => void;
  readonly followPlayer: boolean;
  readonly onFollowPlayerChange: (follow: boolean) => void;
  readonly sceneMode: Scene3DMode;
  readonly onSceneModeChange: (mode: Scene3DMode) => void;
  readonly has3DTarget: boolean;
  readonly sceneCutaway: boolean;
  readonly onSceneCutawayChange: (cutaway: boolean) => void;
  readonly sceneRendererReady: boolean;
  readonly onSceneReset: () => void;
  readonly collapsed: MatchViewProps['collapsed'];
  readonly inspectorOpen: boolean;
  readonly onToggleInspector: () => void;
}

export function ReplayToolbar({
  show3D,
  onShow3DChange,
  round: selectedRound,
  orderedRounds,
  players,
  effectivePlayerId,
  onSelectRound,
  onSelectPlayer,
  layers,
  setLayers,
  floors,
  floor,
  onFloorChange,
  followPlayer,
  onFollowPlayerChange,
  sceneMode,
  onSceneModeChange,
  has3DTarget,
  sceneCutaway,
  onSceneCutawayChange,
  sceneRendererReady,
  onSceneReset,
  collapsed,
  inspectorOpen,
  onToggleInspector,
}: ReplayToolbarProps) {
  return (
    <div className="flex flex-wrap items-center gap-2 border-b border-divider bg-surface-chrome px-3 py-1.5 lg:px-4 [&_[role=radio]]:px-2">
      <Seg name="replay-view" aria-label={t`回放视图`} value={show3D ? '3d' : '2d'}
        options={[{ value: '2d', label: t`2D 地图` }, { value: '3d', label: t`3D 视图` }]}
        onChange={(value) => onShow3DChange(value === '3d')} />
      <span aria-hidden="true" className="hidden h-4 w-px flex-none bg-divider sm:inline-block" />
      <NativeSelect
        size="sm"
        className="w-auto max-w-32"
        aria-label={t`回放范围`}
        value={selectedRound === null ? '' : String(selectedRound)}
        onChange={(event) => {
          const raw = event.currentTarget.value;
          onSelectRound(raw === '' ? null : Number(raw));
        }}
      >
        <option value=""><Trans>整场</Trans></option>
        {orderedRounds.map((round) => (
          <option key={round.number} value={String(round.number)}>
            {t`第 ${round.number} 回合`}
          </option>
        ))}
      </NativeSelect>
      <NativeSelect size="sm" className="w-auto max-w-36 lg:max-w-48" aria-label={t`选手`} value={effectivePlayerId ?? ''}
        onChange={(event) => {
          onSelectPlayer(event.currentTarget.value || null);
        }}>
        <option value=""><Trans>不聚焦选手</Trans></option>
        {players.map((player) => <option key={player.id} value={player.id}>{player.name}</option>)}
      </NativeSelect>
      {!show3D && (
        <Seg<ReplayLayers['paths']>
          name="replay-paths"
          aria-label={t`本回合轨迹`}
          value={layers.paths}
          options={[
            { value: 'off', label: t`隐藏轨迹` },
            { value: 'selected', label: t`个人轨迹`, disabled: effectivePlayerId === null },
            { value: 'all', label: t`全员轨迹` },
          ]}
          onChange={(paths) => setLayers((current) => ({ ...current, paths }))}
        />
      )}
      {/* 图层 floats over the map. It used to open a rail in the flow beside the
          canvas, and opening it took that width from the map and re-scaled it.
          The panel holds settings only: the switches and 楼层. The heat
          legend is read while the map is worked, so it is not in here — it
          sits on the canvas (below) and outlives the panel closing. */}
      <Popover
        label={t`回放图层`}
        width="subnav"
        data-replay-layers=""
        className="flex flex-col gap-4"
        trigger={
          <Button size="sm" variant="secondary">
            <Layers className="size-3.5" aria-hidden="true" />
            <Trans>图层</Trans>
            <ChevronDown className="size-3.5" aria-hidden="true" />
          </Button>
        }
      >
        <section>
          <LayerHeading>
            <Trans>图层</Trans>
          </LayerHeading>
          <div className="flex flex-col gap-2.5">
            <Checkbox
              size="sm"
              checked={layers.players}
              onChange={(next) => setLayers((current) => ({ ...current, players: next }))}
            >
              <Trans>选手位置</Trans>
            </Checkbox>
            {!show3D && <>
            <Checkbox
              size="sm"
              checked={layers.kills}
              onChange={(next) => setLayers((current) => ({ ...current, kills: next }))}
            >
              <Trans>击杀事件</Trans>
            </Checkbox>
            <Checkbox
              size="sm"
              checked={layers.heat}
              onChange={(next) => setLayers((current) => ({ ...current, heat: next }))}
            >
              <Trans>热力叠加</Trans>
            </Checkbox>
            </>}
            <Checkbox size="sm" checked={layers.utilities} onChange={(next) => setLayers((current) => ({ ...current, utilities: next }))}>
              <Trans>投掷物与范围示意</Trans>
            </Checkbox>
            <Checkbox size="sm" checked={layers.bomb} onChange={(next) => setLayers((current) => ({ ...current, bomb: next }))}>
              <Trans>C4 位置</Trans>
            </Checkbox>
          </div>
        </section>

        {/* 楼层 only exists where there is more than one. §10.3 gap 6 left the
            decision here; a two-option segment on a single-storey map would be
            a control that cannot change anything. */}
        {!show3D && layers.heat && floors.length > 1 ? (
          <section className="border-t border-divider pt-3.5">
            <LayerHeading>
              <Trans>楼层</Trans>
            </LayerHeading>
            <NativeSelect
              name="replay-floor"
              size="sm"
              aria-label={t`楼层`}
              value={floor === null ? 'all' : String(floor)}
              onChange={(event) => onFloorChange(event.currentTarget.value === 'all' ? null : Number(event.currentTarget.value))}
            >
              <option value="all"><Trans>全部</Trans></option>
              {floors.map((value) => (
                <option key={value} value={String(value)}><FloorLabel floor={value} /></option>
              ))}
            </NativeSelect>
          </section>
        ) : null}
      </Popover>
      {!show3D && (
        <Checkbox
          size="sm"
          checked={followPlayer}
          disabled={effectivePlayerId === null}
          disabledReason={t`先选择一名选手才能跟随`}
          onChange={onFollowPlayerChange}
        >
          <Trans>跟随所选选手</Trans>
        </Checkbox>
      )}
      <div className="ml-auto flex flex-wrap items-center gap-2">
        {show3D && (
          <div className="flex flex-wrap items-center gap-2" data-replay-3d-controls="">
            <span className="hidden text-xs text-neutral-600 lg:inline" title={t`烟雾与火焰根据回放和地图光照重建。雾、光束、部分悬挂电线和植被动画仍与游戏画面有差异。`}><Trans>近似画面</Trans></span>
            <NativeSelect
              size="sm"
              className="w-auto min-w-0"
              aria-label={t`3D 视角`}
              value={sceneMode}
              onChange={(event) => onSceneModeChange(event.currentTarget.value as Scene3DMode)}
            >
              <option value="free"><Trans>自由视角</Trans></option>
              <option value="follow" disabled={!has3DTarget}><Trans>跟随选手</Trans></option>
              <option value="camera" disabled={!has3DTarget}><Trans>第一人称视角</Trans></option>
            </NativeSelect>
            {sceneMode !== 'camera' && (
              <Checkbox
                size="sm"
                checked={sceneCutaway}
                disabled={!has3DTarget}
                disabledReason={t`当前帧中未找到所选选手，无法开启屋顶剖切`}
                onChange={onSceneCutawayChange}
              >
                <Trans>隐藏屋顶</Trans>
              </Checkbox>
            )}
            {sceneMode !== 'camera' && (
              <Button
                size="sm"
                variant="ghost"
                disabled={!sceneRendererReady}
                {...(!sceneRendererReady ? { disabledReason: t`3D 视图加载完成后可复位视角` } : {})}
                onClick={onSceneReset}
              >
                <Trans>复位视角</Trans>
              </Button>
            )}
            <Scene3DQualityPopover />
          </div>
        )}
        {!collapsed && (
          <>
            {show3D ? <span aria-hidden="true" className="hidden h-4 w-px flex-none bg-divider sm:inline-block" /> : null}
            <Button
              size="sm"
              variant="ghost"
              data-replay-inspector-toggle=""
              aria-pressed={inspectorOpen}
              onClick={onToggleInspector}
            >
              {inspectorOpen ? (
                <>
                  <PanelRightClose className="size-3.5" aria-hidden="true" />
                  <Trans>隐藏详情</Trans>
                </>
              ) : (
                <>
                  <PanelRightOpen className="size-3.5" aria-hidden="true" />
                  <Trans>显示详情</Trans>
                </>
              )}
            </Button>
          </>
        )}
      </div>
    </div>
  );
}
