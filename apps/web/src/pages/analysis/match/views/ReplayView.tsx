/*
 * pages/match/views — 回放与热力图 (`?view=replay`), artboard 「04 2D 回放与热力图」.
 *
 * The one view of the nine that owns a clock. `domain/media/Transport` is
 * controlled and forbidden a `requestAnimationFrame` of its own, so the engine
 * lives here (`usePlaybackClock`), the arithmetic lives in `replayModel.ts`,
 * and the drawing lives in `ReplayCanvas.tsx`.
 *
 * ── The playhead, and why it is not simply the URL ────────────────────────
 *
 * §4.4 makes `tick` part of the address, and it has to stay that way: a link to
 * 「第 21 回合，tick 149 380」 is the whole reason the parameter exists. But a
 * playing replay moves the playhead about fifteen times a second, and writing
 * the address that often would push fifteen entries a second through
 * `setSearchParams` — even with `replace`, that is a router state update and a
 * re-render of the entire workspace per step, and every one of them lands in
 * the session history object.
 *
 * So the playhead is *local while it moves* and *published on a throttle*:
 *
 *   · the effective tick is `local ?? ?tick= ?? the start of the slice`;
 *   · playback writes the address at most once every `TICK_URL_THROTTLE_MS`;
 *   · anything the user did on purpose — a seek, a step, a pause, clicking
 *     「定位」 in the panel — writes immediately, because that is the moment a
 *     copied link is expected to be exact;
 *   · a `?tick=` that this view did not write (a deep link, the Inspector's
 *     「定位」, the Agent's 「定位」) takes over the local playhead. The ref that
 *     remembers what we last wrote is what tells the two apart.
 *
 * Every write is `{ replace: true }`. Scrubbing is not navigation — §4.4's own
 * note on `MatchContextUpdateOptions` says so: 「Pass `{ replace: true }` for a
 * change that should not add a history entry — a playhead scrub, not a click on
 * a round.」
 *
 * ── What the artboard asks for and the backend cannot answer ──────────────
 *
 *   · C4 生命周期 is one of its six layer switches. The frames record a bomb only
 *     from the plant on, so the switch is 「C4 位置」 and claims no carrier or
 *     drop: there is no observation to draw them from.
 *   · 跨比赛 (the third option of its top segment) is a cross-match heat map.
 *     `data/match.ts` is scoped to one demo; the cross-match view already
 *     exists at `/players/:id`.
 *   · the timecode 「01:12.4」 needs the tenths form §10.3 deviation 5 records as
 *     missing from `timeScale.ts`; `Transport`'s 「clock」 gives 01:12.
 *   · 全屏 is not drawn: the canvas is one element of a docked layout and there
 *     is no product decision about what the rest of the shell does behind it.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronDown, Layers, LoaderCircle, PanelRightClose, PanelRightOpen } from 'lucide-react';
import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { useMatchAnalysis, useMatchHeatPoints, useMatchReplay, useMapRadarOverview, analysisIsMissing } from '../../../../data/match';
import { dataErrorMessage } from '../../../../data/errors';
import { useNativeShell } from '../../../../data/nativeShell';
import { Skeleton } from '../../../../design/data';
import { Alert, Popover, StatusDot } from '../../../../design/feedback';
import { Button, Checkbox, NativeSelect, Seg, Slider } from '../../../../design/primitives';
import {
  DEFAULT_HEAT_GRID_SIZE,
  DEFAULT_HEAT_STEPS,
  HeatLegend,
  binWorldSamples,
  describeEngagement,
  resolveMapCalibration,
  type HeatDistribution,
} from '../../../../domain/map';
import { EvidenceRow, formatWeaponName, type EvidenceItem } from '../../../../domain/match';
import { DEFAULT_PLAYBACK_RATES, Transport } from '../../../../domain/media';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import { NotAnalysedState } from './viewChrome';
import { mapDisplayName } from '../matchModel';
import type { MatchVideoAction, MatchVideoSelection, MatchViewModule, MatchViewProps } from '../viewContract';
import { ReplayCanvas, type ReplayLayerVisibility } from '../../../../domain/map/ReplayCanvas';
import { Scene3DQualityPopover } from '../../../../domain/scene3d/Scene3DQualityPopover';
import { Scene3DView } from '../../../../domain/scene3d/Scene3DView';
import type { Scene3DMode } from '../../../../domain/scene3d/types';
import {
  buildEngagements,
  buildPlayerTracks,
  clampTick,
  currentEventId,
  defaultFocusPlayerId,
  frameIndexAtTick,
  interpolateReplayFrame,
  projectileTrails,
  heatFloors,
  heatSamplesOf,
  playerFocusBounds,
  playerMarkers,
  replayEventRows,
  roundBounds,
  roundEvents,
  sliceReplay,
  type ReplayEventRow,
} from '../../../../domain/map/replayModel';
import { usePlaybackClock } from './usePlaybackClock';
import { highlightSelection, matchHighlights, playerNameIndex } from './highlightModel';
import { formatMillisecondTimecode } from '../../../../design/timeline';

/**
 * One address write a second while playing.
 *
 * The lower bound is what a person notices: a link copied mid-playback is
 * within one second of what they are looking at, which is under the length of
 * the shortest thing anyone clips. The upper bound is the router: each write is
 * a full workspace re-render, and at the 15 Hz step rate anything under ~500 ms
 * would put the address on the critical path of the animation.
 */
export const TICK_URL_THROTTLE_MS = 1_000;

const EMPTY_SCENE_REPLAY = { frames: [], heDetonations: [], bulletTraces: [] } as const;

const EMPTY_DISTRIBUTION: HeatDistribution = {
  bins: [],
  gridSize: DEFAULT_HEAT_GRID_SIZE,
  steps: DEFAULT_HEAT_STEPS,
  sampleCount: 0,
  skippedCount: 0,
  minWeight: 0,
  maxWeight: 0,
};

const DEFAULT_LAYERS: ReplayLayerVisibility = {
  // Replay starts with the current action; historical overlays are opt-in.
  players: true,
  paths: false,
  kills: false,
  heat: false,
  utilities: true,
  bomb: true,
};

/* ── shared In/Out range between ReplayBody and ReplayInspector ──────────── */

interface ReplayRangeState {
  readonly provided: boolean;
  readonly clipInTick: number | null;
  readonly clipOutTick: number | null;
  readonly setClipInTick: (tick: number | null) => void;
  readonly setClipOutTick: (tick: number | null) => void;
  readonly inspectorOpen: boolean;
  readonly setInspectorOpen: (open: boolean | ((current: boolean) => boolean)) => void;
}

const NO_REPLAY_RANGE: ReplayRangeState = {
  provided: false,
  clipInTick: null,
  clipOutTick: null,
  setClipInTick: () => undefined,
  setClipOutTick: () => undefined,
  inspectorOpen: true,
  setInspectorOpen: () => undefined,
};

const ReplayRangeContext = createContext<ReplayRangeState>(NO_REPLAY_RANGE);

function ReplayRangeProvider({ children }: { readonly children: ReactNode }) {
  const [clipInTick, setClipInTick] = useState<number | null>(null);
  const [clipOutTick, setClipOutTick] = useState<number | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const value = useMemo<ReplayRangeState>(
    () => ({
      provided: true,
      clipInTick,
      clipOutTick,
      setClipInTick,
      setClipOutTick,
      inspectorOpen,
      setInspectorOpen,
    }),
    [clipInTick, clipOutTick, inspectorOpen],
  );
  return <ReplayRangeContext.Provider value={value}>{children}</ReplayRangeContext.Provider>;
}

function useReplayClipRange() {
  const shared = useContext(ReplayRangeContext);
  const [localIn, setLocalIn] = useState<number | null>(null);
  const [localOut, setLocalOut] = useState<number | null>(null);
  const [localInspectorOpen, setLocalInspectorOpen] = useState(true);
  return shared.provided
    ? shared
    : {
        provided: false,
        clipInTick: localIn,
        clipOutTick: localOut,
        setClipInTick: setLocalIn,
        setClipOutTick: setLocalOut,
        inspectorOpen: localInspectorOpen,
        setInspectorOpen: setLocalInspectorOpen,
      };
}

function resolveMarkedClipRange(
  clipInTick: number | null,
  clipOutTick: number | null,
): { readonly startTick: number; readonly endTick: number } | null {
  if (clipInTick === null || clipOutTick === null || clipInTick === clipOutTick) return null;
  return {
    startTick: Math.min(clipInTick, clipOutTick),
    endTick: Math.max(clipInTick, clipOutTick),
  };
}

function buildMarkedClipSelection({
  round,
  playerId,
  playerName,
  range,
  tickRate,
}: {
  readonly round: number | null;
  readonly playerId: string;
  readonly playerName: string | null;
  readonly range: { readonly startTick: number; readonly endTick: number };
  readonly tickRate: number;
}): MatchVideoSelection {
  return {
    ...(round === null ? {} : { round }),
    playerId,
    label: `${playerName ?? playerId} · ${formatMillisecondTimecode(range.startTick / tickRate)}–${formatMillisecondTimecode(range.endTick / tickRate)}`,
    startTick: range.startTick,
    endTick: range.endTick,
    tickRate,
  };
}

/* ── the body ────────────────────────────────────────────────────────────── */

function ReplayBody({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
  const id = demoId === '' ? null : demoId;
  const analysis = useMatchAnalysis(id);
  const replay = useMatchReplay(id, { enabled: true });
  const heat = useMatchHeatPoints(id);
  const mapName = analysis.data?.map_name ?? null;
  const radar = useMapRadarOverview(mapName);
  const shell = useNativeShell();
  const radarSrc = radar.data?.browser_displayable === true && radar.data.image_url !== null
    ? shell.mediaSrc(radar.data.image_url)
    : null;

  const [layers, setLayers] = useState<ReplayLayerVisibility>(DEFAULT_LAYERS);
  const [floor, setFloor] = useState<number | null>(null);
  const [playing, setPlaying] = useState(false);
  const [seekRevision, setSeekRevision] = useState(0);
  const [rate, setRate] = useState(1);
  const [show3D, setShow3D] = useState(false);
  const [followPlayer, setFollowPlayer] = useState(false);
  const [sceneMode, setSceneMode] = useState<Scene3DMode>('free');
  const [sceneCutaway, setSceneCutaway] = useState(false);
  const [sceneResetToken, setSceneResetToken] = useState(0);
  const [sceneRendererReady, setSceneRendererReady] = useState(false);
  const [clearedPlayer, setClearedPlayer] = useState(false);
  const [playhead, setPlayhead] = useState<number | null>(null);
  const {
    clipInTick,
    clipOutTick,
    setClipInTick,
    setClipOutTick,
    inspectorOpen,
    setInspectorOpen,
  } = useReplayClipRange();

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- explicit URL player selection restores focus
    if (context.player !== null) setClearedPlayer(false);
  }, [context.player]);

  /* What this view last wrote into `?tick=`. Anything else arriving there came
     from somewhere the local playhead has to yield to. */
  const written = useRef<number | null>(null);
  const wroteAt = useRef(0);

  const bounds = useMemo(() => roundBounds(analysis.data, context.round), [analysis.data, context.round]);
  const slice = useMemo(() => sliceReplay(replay.data, bounds), [replay.data, bounds]);
  const sceneReplay = slice ?? EMPTY_SCENE_REPLAY;
  const sceneRounds = useMemo(() => analysis.data?.rounds.map((round) => ({
    startTick: round.start_tick, endTick: round.end_tick,
  })), [analysis.data]);
  const orderedRounds = useMemo(
    () => (analysis.data?.rounds ?? []).toSorted((left, right) => left.number - right.number),
    [analysis.data?.rounds],
  );
  const events = useMemo(() => roundEvents(analysis.data, context.round), [analysis.data, context.round]);

  const effectiveTick = slice === null ? null : clampTick(playhead ?? context.tick ?? slice.startTick, slice);
  const liveTick = useRef<number | null>(effectiveTick);
  const readLiveTick = useCallback(() => liveTick.current ?? 0, []);
  // Reset only for a changed data slice or an explicit seek. The 30 Hz React
  // publication must not overwrite a newer animation-frame sample of this clock.
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- resets only for a changed slice, as the comment above says
  useLayoutEffect(() => { liveTick.current = effectiveTick; }, [slice]);
  const frameIndex = slice === null || effectiveTick === null ? -1 : frameIndexAtTick(slice.frames, effectiveTick);

  const tracks = useMemo(
    () => (slice === null ? { paths: [], stride: 1, frameCount: 0 } : buildPlayerTracks(slice.frames, frameIndex)),
    [slice, frameIndex],
  );
  const presentation = useMemo(() => slice === null || effectiveTick === null ? null : interpolateReplayFrame(slice.frames, effectiveTick, slice.tickRate), [slice, effectiveTick]);
  const markers = useMemo(() => playerMarkers(presentation), [presentation]);
  const utilityTrails = useMemo(() => slice === null || frameIndex < 0 ? [] : projectileTrails(slice.frames, slice.frames[frameIndex]!.tick, slice.tickRate), [slice, frameIndex]);
  const duels = useMemo(
    () => buildEngagements(events, slice?.frames ?? []),
    [events, slice],
  );
  /* The same default the Inspector resolves — unless the user explicitly cleared player focus. */
  const effectivePlayerId = context.player ?? (clearedPlayer ? null : defaultFocusPlayerId(slice, analysis.data?.players ?? []));
  const focusedEngagements = useMemo(
    () => effectivePlayerId === null
      ? duels.engagements
      : duels.engagements.filter(
          (engagement) =>
            engagement.attacker.playerId === effectivePlayerId
            || engagement.victim.playerId === effectivePlayerId,
        ),
    [duels.engagements, effectivePlayerId],
  );

  const focusBounds = useMemo(() => followPlayer ? playerFocusBounds(presentation, effectivePlayerId) : null,
    [followPlayer, presentation, effectivePlayerId]);

  const calibration = useMemo(
    () => (mapName === null ? null : resolveMapCalibration(mapName, radar.data?.transform)),
    [mapName, radar.data],
  );
  const samples = useMemo(() => heatSamplesOf(heat.data, context.round), [heat.data, context.round]);
  const distribution = useMemo(() => {
    if (calibration === null) return EMPTY_DISTRIBUTION;
    return binWorldSamples(samples, calibration, floor === null ? {} : { floor });
  }, [calibration, samples, floor]);
  const floors = useMemo(() => heatFloors(heat.data), [heat.data]);

  /* A `?tick=` this view did not write wins over the local playhead — that is
     「定位」 from the panel, a deep link, or the Agent. */
  useEffect(() => {
    if (context.tick !== null && context.tick !== written.current) {
      liveTick.current = slice === null ? context.tick : clampTick(context.tick, slice);
      setSeekRevision((revision) => revision + 1);
      setPlayhead(context.tick);
    }
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- only a changed `?tick=` seeks, as the comment above says
  }, [context.tick]);

  /* A different round is a different slice; the playhead from the old one is
     meaningless in it. The shell already dropped `?tick=` (workspaceContext), so
     this only has to drop the local copy. */
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- drops the old round's playhead and stops playback for a new round
    setPlayhead(null);
    liveTick.current = context.tick ?? slice?.startTick ?? null;
    setPlaying(false);
    setClipInTick(null);
    setClipOutTick(null);
    written.current = null;
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- only a different round or Demo resets, as the comment above says
  }, [context.round, demoId]);

  const publishTick = (tick: number, immediate: boolean) => {
    const now = Date.now();
    if (!immediate && now - wroteAt.current < TICK_URL_THROTTLE_MS) return;
    wroteAt.current = now;
    written.current = Math.round(tick);
    updateContext({ tick: Math.round(tick) }, { replace: true });
  };

  const seekTo = (tick: number) => {
    if (slice === null) return;
    const next = clampTick(tick, slice);
    liveTick.current = next;
    setSeekRevision((revision) => revision + 1);
    setPlayhead(next);
    publishTick(next, true);
  };

  usePlaybackClock({
    playing: playing && slice !== null,
    onFrame: (elapsedSeconds) => {
      if (slice !== null && liveTick.current !== null) liveTick.current = clampTick(liveTick.current + elapsedSeconds * rate * slice.tickRate, slice);
    },
    onAdvance: () => {
      if (slice === null || effectiveTick === null) return;
      const next = liveTick.current ?? effectiveTick;
      if (next >= slice.endTick) {
        setPlayhead(slice.endTick);
        setPlaying(false);
        publishTick(slice.endTick, true);
        return;
      }
      setPlayhead(next);
      publishTick(next, false);
    },
  });

  /* ── the three states ──────────────────────────────────────────────────── */

  if (analysisIsMissing(analysis.error)) {
    return (
      <ViewFrame state="empty">
        <NotAnalysedState demoId={demoId} />
      </ViewFrame>
    );
  }

  const replayError = dataErrorMessage(replay.error);
  const heatError = dataErrorMessage(heat.error);
  const status = replay.isPending || analysis.isPending ? 'loading' : slice === null ? 'empty' : 'ready';
  const durationSeconds = slice === null ? 0 : (slice.endTick - slice.startTick) / slice.tickRate;
  const currentSeconds =
    slice === null || effectiveTick === null ? 0 : (effectiveTick - slice.startTick) / slice.tickRate;
  const totalTicks = slice === null ? 0 : Math.max(0, slice.endTick - slice.startTick);
  const currentTickOffset = slice === null || effectiveTick === null ? 0 : Math.round(effectiveTick - slice.startTick);
  const clipRange = resolveMarkedClipRange(clipInTick, clipOutTick);
  const clipInPercent = slice === null || clipInTick === null || totalTicks <= 0
    ? null
    : Math.max(0, Math.min(100, ((clipInTick - slice.startTick) / totalTicks) * 100));
  const clipOutPercent = slice === null || clipOutTick === null || totalTicks <= 0
    ? null
    : Math.max(0, Math.min(100, ((clipOutTick - slice.startTick) / totalTicks) * 100));
  const clipInSeconds = slice === null || clipInTick === null
    ? undefined
    : (clipInTick - slice.startTick) / slice.tickRate;
  const clipOutSeconds = slice === null || clipOutTick === null
    ? undefined
    : (clipOutTick - slice.startTick) / slice.tickRate;
  const effectivePlayer = analysis.data?.players.find((player) => player.id === effectivePlayerId) ?? null;
  const highlight = matchHighlights(analysis.data).find((entry) => entry.id === context.highlight) ?? null;
  const loadingReason = status === 'loading' ? t`正在加载回放数据` : undefined;
  const markDisabledReason = loadingReason ?? (status !== 'ready' || effectiveTick === null ? t`当前没有可用的回放帧` : undefined);
  const createClipDisabledReason = loadingReason !== undefined
    ? loadingReason
    : addToVideo.disabled
      ? addToVideo.disabledReason
      : effectivePlayerId === null
        ? t`先选择这个镜头跟随的选手`
        : clipRange === null || slice === null
          ? t`先在回放中设置不同的入点和出点`
          : undefined;
  const selectedDuel = duels.engagements.find((duel) => duel.id === context.evidence) ?? null;
  const has3DTarget = slice !== null && frameIndex >= 0
    && slice.frames[frameIndex]?.players.some((player) => player.id === effectivePlayerId) === true;

  const label =
    context.round === null
      ? t`${mapDisplayName(mapName) ?? demoId} 全场回放`
      : t`${mapDisplayName(mapName) ?? demoId} 第 ${context.round} 回合`;

  return (
    <ViewFrame state={status === 'loading' ? 'loading' : status === 'empty' ? 'empty' : 'ready'}>
      <div className="flex flex-wrap items-center gap-2 border-b border-divider bg-surface-chrome px-3 py-1.5 lg:px-4">
        <Seg name="replay-view" aria-label={t`回放视图`} value={show3D ? '3d' : '2d'}
          options={[{ value: '2d', label: t`2D 地图` }, { value: '3d', label: t`3D 视图` }]}
          onChange={(value) => setShow3D(value === '3d')} />
        <span aria-hidden="true" className="hidden h-4 w-px flex-none bg-divider sm:inline-block" />
        <NativeSelect
          size="sm"
          className="w-auto max-w-32"
          aria-label={t`回放范围`}
          value={context.round === null ? '' : String(context.round)}
          onChange={(event) => {
            const raw = event.currentTarget.value;
            updateContext({ round: raw === '' ? null : Number(raw) });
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
            const next = event.currentTarget.value || null;
            setClearedPlayer(next === null);
            updateContext({ player: next });
          }}>
          <option value=""><Trans>不聚焦选手</Trans></option>
          {(analysis.data?.players ?? []).map((player) => <option key={player.id} value={player.id}>{player.name}</option>)}
        </NativeSelect>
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
                checked={layers.paths}
                onChange={(next) => setLayers((current) => ({ ...current, paths: next }))}
              >
                <Trans>移动路线</Trans>
              </Checkbox>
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
                onChange={(event) => setFloor(event.currentTarget.value === 'all' ? null : Number(event.currentTarget.value))}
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
            onChange={setFollowPlayer}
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
                onChange={(event) => setSceneMode(event.currentTarget.value as Scene3DMode)}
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
                  onChange={setSceneCutaway}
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
                  onClick={() => setSceneResetToken((value) => value + 1)}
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
                onClick={() => setInspectorOpen((open) => !open)}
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
      {/* ── canvas + transport ─────────────────────────────────────────── */}
      <div className="@container flex min-h-0 min-w-0 flex-1 flex-col">
        {!show3D && layers.heat && heatError !== null ? (
          <div className="m-3.5 mb-0">
            <Alert
              variant="danger"
              action={{ label: <Trans>重试</Trans>, onAction: () => void heat.refetch() }}
            >
              <Trans>热力数据没能读出来：{heatError}</Trans>
            </Alert>
          </div>
        ) : null}
        {!show3D && !radar.isPending && radar.data?.transform === undefined ? (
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
              overviewTransform={radar.data?.transform}
              basemap={radarSrc === null ? undefined : (
                <img src={radarSrc} alt="" className="size-full object-fill opacity-35" data-replay-basemap />
              )}
              label={label}
              status={status}
              layers={layers}
              markers={markers}
              projectiles={presentation?.projectiles ?? []}
              projectileTrails={utilityTrails}
              seconds={presentation === null || slice === null ? 0 : presentation.tick / slice.tickRate}
              bomb={presentation?.bomb ?? null}
              focusBounds={focusBounds}
              paths={tracks.paths}
              engagements={focusedEngagements}
              distribution={distribution}
              selectedPlayerId={effectivePlayerId}
              onSelectPlayer={(playerId) => {
                const next = playerId === effectivePlayerId ? null : playerId;
                setClearedPlayer(next === null);
                updateContext({ player: next });
              }}
              selectedEngagementId={context.evidence}
              onSelectEngagement={(engagementId) => {
                const duel = duels.engagements.find((entry) => entry.id === engagementId);
                updateContext(
                  { evidence: engagementId, ...(duel === undefined ? {} : { tick: duel.tick }) },
                  { replace: true },
                );
                if (duel !== undefined) {
                  setPlayhead(duel.tick);
                  liveTick.current = duel.tick;
                  written.current = duel.tick;
                  wroteAt.current = Date.now();
                }
              }}
              {...(context.round === null
                ? {}
                : { heatSubject: t`第 ${context.round} 回合的位置事件` })}
              {...(replayError === null
                ? {}
                : { error: { message: <Trans>读不到这场比赛的回放：{replayError}</Trans>, onRetry: () => void replay.refetch() } })}
              emptyDescription={
                context.round === null ? (
                  <Trans>这场比赛还没有可用的回放帧。</Trans>
                ) : (
                  <Trans>第 {context.round} 回合落在回放流的范围之外。</Trans>
                )
              }
              emptyActions={
                context.round === null ? null : (
                  <Button variant="secondary" onClick={() => updateContext({ round: null })}>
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
                    action={{ label: <Trans>重试</Trans>, onAction: () => void replay.refetch() }}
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
                  frames={sceneReplay.frames}
                  heDetonations={sceneReplay.heDetonations}
                  bulletTraces={sceneReplay.bulletTraces}
                  dynamicProps={slice?.dynamicProps}
                  replayEvents={slice ?? undefined}
                  rounds={sceneRounds}
                  tick={effectiveTick ?? 0}
                  readTick={readLiveTick}
                  playing={playing} seekRevision={seekRevision}
                  tickRate={slice?.tickRate ?? 64}
                  selectedPlayerId={effectivePlayerId}
                  onSelectPlayer={(playerId) => {
                    const next = playerId === effectivePlayerId ? null : playerId;
                    setClearedPlayer(next === null);
                    updateContext({ player: next });
                  }}
                  showPlayers={layers.players}
                  showUtilities={layers.utilities}
                  showBomb={layers.bomb}
                  showTopBar={false}
                  mode={sceneMode}
                  onModeChange={setSceneMode}
                  cutaway={sceneCutaway}
                  onCutawayChange={setSceneCutaway}
                  resetToken={sceneResetToken}
                  onRendererReadyChange={setSceneRendererReady}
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

        <div
          data-replay-transport=""
          className="flex flex-none flex-col gap-1.5 border-t border-divider bg-surface-chrome px-3 py-1.5 lg:px-4"
        >
          <div data-replay-scrubber="" className="relative flex items-center py-0.5">
            {clipInPercent !== null && clipOutPercent !== null ? (
              <span
                aria-hidden="true"
                data-replay-range-band=""
                className="pointer-events-none absolute top-1/2 h-2 -translate-y-1/2 rounded-full bg-accent-200"
                style={{
                  left: `${String(Math.min(clipInPercent, clipOutPercent))}%`,
                  width: `${String(Math.abs(clipOutPercent - clipInPercent))}%`,
                }}
              />
            ) : null}
            {clipInPercent === null ? null : (
              <span
                aria-hidden="true"
                data-replay-in-mark=""
                className="pointer-events-none absolute top-1/2 z-10 h-3 w-0.5 -translate-y-1/2 bg-accent-700"
                style={{ left: `${String(clipInPercent)}%` }}
              />
            )}
            {clipOutPercent === null ? null : (
              <span
                aria-hidden="true"
                data-replay-out-mark=""
                className="pointer-events-none absolute top-1/2 z-10 h-3 w-0.5 -translate-y-1/2 bg-accent-700"
                style={{ left: `${String(clipOutPercent)}%` }}
              />
            )}
            <Slider
              min={0}
              max={Math.max(1, totalTicks)}
              step={1}
              value={currentTickOffset}
              disabled={status !== 'ready' || totalTicks <= 0}
              aria-label={t`回放进度`}
              valueText={formatMillisecondTimecode(currentSeconds)}
              onChange={(offset) => {
                setPlaying(false);
                if (slice !== null) {
                  const next = clampTick(slice.startTick + offset, slice);
                  liveTick.current = next;
                  setSeekRevision((revision) => revision + 1);
                  setPlayhead(next);
                }
              }}
              onCommit={(offset) => {
                if (slice !== null) seekTo(slice.startTick + offset);
              }}
            />
          </div>
          <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
            <Transport
              className="flex-wrap gap-2"
              currentTime={currentSeconds}
              durationSeconds={durationSeconds}
              playing={playing}
              disabled={status !== 'ready'}
              {...(loadingReason === undefined ? {} : { disabledReason: loadingReason })}
              {...(clipInSeconds === undefined ? {} : { inPoint: clipInSeconds })}
              {...(clipOutSeconds === undefined ? {} : { outPoint: clipOutSeconds })}
              timecode="clock"
              fps={slice?.tickRate ?? 64}
              rate={rate}
              rates={DEFAULT_PLAYBACK_RATES}
              onTogglePlay={() => {
                if (playing && liveTick.current !== null) {
                  setPlayhead(liveTick.current);
                  publishTick(liveTick.current, true);
                } else if (!playing && slice !== null && (liveTick.current ?? effectiveTick ?? slice.startTick) >= slice.endTick) {
                  liveTick.current = slice.startTick;
                  setSeekRevision((revision) => revision + 1);
                  setPlayhead(slice.startTick);
                  publishTick(slice.startTick, true);
                }
                setPlaying((current) => !current);
              }}
              onSeek={(seconds) => {
                setPlaying(false);
                if (slice !== null) seekTo(slice.startTick + Math.round(seconds * slice.tickRate));
              }}
              onRateChange={setRate}
            />
            <div
              className="flex min-w-0 flex-wrap items-center gap-1.5"
              data-replay-clip-range=""
              data-replay-tick={effectiveTick ?? ''}
            >
              {clipInTick === null && clipOutTick === null ? null : (
                <span className="whitespace-nowrap font-mono text-xs tabular-nums text-neutral-600">
                  <Trans>选段</Trans>{' '}
                  {clipInTick === null ? '—' : formatMillisecondTimecode(clipInTick / (slice?.tickRate ?? 64))}
                  {' – '}
                  {clipOutTick === null ? '—' : formatMillisecondTimecode(clipOutTick / (slice?.tickRate ?? 64))}
                </span>
              )}
              <Button
                size="sm"
                variant="secondary"
                disabled={status !== 'ready' || effectiveTick === null}
                {...(markDisabledReason === undefined ? {} : { disabledReason: markDisabledReason })}
                onClick={() => setClipInTick(effectiveTick === null ? null : Math.round(effectiveTick))}
              >
                <Trans>设入点</Trans>
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={status !== 'ready' || effectiveTick === null}
                {...(markDisabledReason === undefined ? {} : { disabledReason: markDisabledReason })}
                onClick={() => setClipOutTick(effectiveTick === null ? null : Math.round(effectiveTick))}
              >
                <Trans>设出点</Trans>
              </Button>
              {clipInTick === null && clipOutTick === null ? null : (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    setClipInTick(null);
                    setClipOutTick(null);
                  }}
                >
                  <Trans>清除选段</Trans>
                </Button>
              )}
              <Button
                size="sm"
                variant={createClipDisabledReason === undefined ? 'primary' : 'secondary'}
                disabled={createClipDisabledReason !== undefined}
                {...(createClipDisabledReason === undefined ? {} : { disabledReason: createClipDisabledReason })}
                onClick={() => {
                  if (clipRange === null || effectivePlayerId === null || slice === null) return;
                  addToVideo.onAdd?.(buildMarkedClipSelection({
                    round: context.round,
                    playerId: effectivePlayerId,
                    playerName: effectivePlayer?.name ?? null,
                    range: clipRange,
                    tickRate: slice.tickRate,
                  }));
                }}
              >
                <Trans>把选段加入作品</Trans>
              </Button>
              {highlight === null ? null : (
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={addToVideo.disabled}
                  {...(addToVideo.disabledReason === undefined ? {} : { disabledReason: addToVideo.disabledReason })}
                  onClick={() => addToVideo.onAdd?.(highlightSelection(highlight))}
                >
                  <Trans>加入当前高光</Trans>
                </Button>
              )}
            </div>
          </div>
        </div>
      </div>
    </ViewFrame>
  );
}

/* ── the Inspector: artboard 04's 「事件（列表视图）」 ─────────────────────── */

function ReplayInspector({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
  const id = demoId === '' ? null : demoId;
  const analysis = useMatchAnalysis(id);
  /* The same read the body holds — TanStack dedupes it by key — so the panel
     can resolve the same default focus the body's 选手 select shows. */
  const replay = useMatchReplay(id, { enabled: true });
  const bounds = useMemo(() => roundBounds(analysis.data, context.round), [analysis.data, context.round]);
  const slice = useMemo(() => sliceReplay(replay.data, bounds), [replay.data, bounds]);
  const focusedPlayerId = context.player ?? defaultFocusPlayerId(slice, analysis.data?.players ?? []);
  const focusedPlayer = analysis.data?.players.find((player) => player.id === focusedPlayerId) ?? null;
  const events = useMemo(() => roundEvents(analysis.data, context.round), [analysis.data, context.round]);
  const rows = useMemo(() => replayEventRows(events), [events]);
  const current = currentEventId(rows, context.tick);
  const tickRate = slice?.tickRate ?? analysis.data?.tick_rate;
  const names = playerNameIndex(analysis.data);
  const highlight = matchHighlights(analysis.data).find((entry) => entry.id === context.highlight) ?? null;
  const { clipInTick, clipOutTick, inspectorOpen } = useReplayClipRange();
  const clipRange = resolveMarkedClipRange(clipInTick, clipOutTick);

  if (!collapsed && !inspectorOpen) return null;

  /* Unified range eligibility with the bottom 「把选段加入作品」 bar: never allow
     submitting a clip without an explicit In/Out range, highlight, or round
     bounds. When nothing is selectable in the Inspector, hide the redundant
     disabled footer button so it does not compete with the transport bar. */
  let inspectorSelection: MatchVideoSelection | undefined;
  let inspectorAddLabel: ReactNode = <Trans>加入作品</Trans>;
  let inspectorDisabledReason: string | undefined = addToVideo.disabled ? addToVideo.disabledReason : undefined;

  if (clipRange !== null && focusedPlayerId !== null && slice !== null) {
    inspectorSelection = buildMarkedClipSelection({
      round: context.round,
      playerId: focusedPlayerId,
      playerName: focusedPlayer?.name ?? null,
      range: clipRange,
      tickRate: slice.tickRate,
    });
  } else if (highlight !== null) {
    inspectorSelection = highlightSelection(highlight);
    inspectorAddLabel = <Trans>加入当前高光</Trans>;
  } else if (context.round !== null && bounds !== null && bounds.endTick > bounds.startTick) {
    inspectorSelection = {
      round: context.round,
      ...(focusedPlayerId === null ? {} : { playerId: focusedPlayerId }),
      startTick: bounds.startTick,
      endTick: bounds.endTick,
      ...(tickRate === undefined ? {} : { tickRate }),
    };
    inspectorAddLabel = <Trans>把这个回合加入作品</Trans>;
  } else if (inspectorDisabledReason === undefined) {
    inspectorDisabledReason = focusedPlayerId === null
      ? t`先选择这个镜头跟随的选手`
      : t`先在回放中设置不同的入点和出点`;
  }

  const inspectorAddToVideo: MatchVideoAction = inspectorDisabledReason === undefined
    ? addToVideo
    : { ...addToVideo, disabled: true, disabledReason: inspectorDisabledReason };

  const title =
    context.round === null ? <Trans>整场 · 事件</Trans> : <Trans>第 {context.round} 回合 · 事件</Trans>;

  return (
    <MatchInspectorPanel
      title={title}
      summary={<Trans>事件 {rows.length} 条</Trans>}
      addToVideo={inspectorAddToVideo}
      addLabel={inspectorAddLabel}
      addVariant={clipRange !== null ? 'secondary' : 'primary'}
      hideAddAction={inspectorSelection === undefined}
      {...(inspectorSelection === undefined ? {} : { selection: inspectorSelection })}
      hideSummaryAddAction
      collapsed={collapsed}
    >
      <div className="flex min-h-0 flex-1 flex-col gap-3">
        {clipRange !== null && slice !== null ? (
          <div
            data-replay-inspector-range=""
            className="flex items-center justify-between gap-2 rounded-md border border-accent-200 bg-accent-100 px-2.5 py-1.5 text-xs text-accent-800"
          >
            <span className="font-medium"><Trans>选段</Trans></span>
            <span className="font-mono tabular-nums">
              {formatMillisecondTimecode(clipRange.startTick / slice.tickRate)}
              {' – '}
              {formatMillisecondTimecode(clipRange.endTick / slice.tickRate)}
            </span>
          </div>
        ) : null}
        {analysis.isPending ? (
          <div className="flex flex-col gap-2 p-1">
            <Skeleton width="90%" />
            <Skeleton width="76%" />
            <Skeleton width="84%" />
          </div>
        ) : rows.length === 0 ? (
          <div
            data-replay-events-empty=""
            className="flex flex-col gap-2.5 rounded-md border border-divider bg-surface-chrome px-3 py-3 text-left"
          >
            <div className="flex flex-col gap-1">
              <p className="text-sm font-medium text-text">
                <Trans>这一段没有可列出的事件</Trans>
              </p>
              <p className="text-xs leading-relaxed text-neutral-600">
                <Trans>点击回合、击杀事件或设置入/出点以加入作品</Trans>
              </p>
            </div>
            {context.round === null ? null : (
              <div>
                <Button size="sm" variant="secondary" onClick={() => updateContext({ round: null })}>
                  <Trans>看整场</Trans>
                </Button>
              </div>
            )}
          </div>
        ) : (
          <ul
            data-replay-events=""
            className="min-h-0 flex-1 list-none overflow-y-auto overscroll-y-contain"
          >
            {rows.map((row) => (
              <li key={row.id}>
                <EvidenceRow
                  evidence={toEvidenceItem(row, names)}
                  density="default"
                  {...(tickRate === undefined ? {} : { tickRate })}
                  selected={row.id === current}
                  onLocate={() =>
                    updateContext({ round: row.round, evidence: row.id, tick: row.tick }, { replace: true })
                  }
                />
              </li>
            ))}
          </ul>
        )}
      </div>
    </MatchInspectorPanel>
  );
}

/**
 * A row of the panel list, in the shape `EvidenceRow` takes.
 *
 * The qualifier line is authored here rather than in `replayModel.ts` because
 * every visible sentence goes through a Lingui macro (§5.1) and a macro yields
 * an element, which a `unit`-project module cannot hold.
 */
function toEvidenceItem(row: ReplayEventRow, names: ReadonlyMap<string, string>): EvidenceItem {
  const bombIcon = BOMB_ICON[row.wireKind];

  return {
    id: row.id,
    tick: row.tick,
    kind: row.kind,
    round: row.round,
    ...(row.actor === null ? {} : { actor: <span>{names.get(row.actor) ?? row.actor}</span> }),
    ...(row.target === null ? {} : { target: <span>{names.get(row.target) ?? row.target}</span> }),
    ...(row.weapon === null || row.weapon === '' ? {} : { weapon: formatWeaponName(row.weapon) }),
    ...(row.wireKind !== 'kill' ? {} : { kill: { weapon: row.weapon, marks: row.marks } }),
    ...(bombIcon === undefined ? {} : { gameIcon: bombIcon }),
  };
}

const BOMB_ICON: Partial<Record<ReplayEventRow['wireKind'], string>> = {
  bomb_plant: 'equipment/c4',
  bomb_defuse: 'equipment/defuser',
  bomb_explode: 'equipment/planted_c4',
};

/* ── small pieces ────────────────────────────────────────────────────────── */

/**
 * 回放 does not use `viewChrome`'s `ViewFrame`.
 *
 * That frame is a padded stack of bordered panels, which is what the supplement
 * artboard draws for the other eight views. Artboard 04 draws this one
 * full-bleed — a toolbar, a canvas that takes the rest, and a transport bar
 * pinned to the bottom (the artboard's layer rail is the 图层 popover here, so
 * opening it changes no layout) — so a `p-6` gutter and a panel border would be
 * a second box around a page that is already the box. The two probe attributes
 * are the same, so a test or a bug report can read the state of any of the nine
 * the same way; see the report for the consolidation this leaves open.
 */
function ViewFrame({ state, children }: { readonly state: string; readonly children: ReactNode }) {
  return (
    <section
      data-match-view="replay"
      data-match-view-state={state}
      className="flex min-h-0 min-w-0 flex-1 flex-col"
    >
      {children}
    </section>
  );
}

function LayerHeading({ children }: { readonly children: ReactNode }) {
  return <h2 className="mb-2.5 font-heading text-xs tracking-caps text-neutral-600">{children}</h2>;
}

function FloorLabel({ floor }: { readonly floor: number }) {
  if (floor === 0) return <Trans>地面</Trans>;
  if (floor === 1) return <Trans>高层</Trans>;
  return <Trans>第 {floor} 层</Trans>;
}

export const ReplayView: MatchViewModule = {
  inspectorMode: 'persistent',
  id: 'replay',
  Body: ReplayBody,
  Inspector: ReplayInspector,
  Provider: ReplayRangeProvider,
};
