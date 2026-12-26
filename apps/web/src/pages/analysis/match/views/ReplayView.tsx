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
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { useMatchAnalysis, useMatchHeatPoints, useMatchReplay, useMapRadarOverview, analysisIsMissing } from '../../../../data/match';
import { dataErrorMessage } from '../../../../data/errors';
import { useNativeShell } from '../../../../data/nativeShell';
import {
  DEFAULT_HEAT_GRID_SIZE,
  DEFAULT_HEAT_STEPS,
  binWorldSamples,
  resolveMapCalibration,
  type HeatDistribution,
} from '../../../../domain/map';
import type { Scene3DMode } from '../../../../domain/scene3d/types';
import {
  buildEngagements,
  buildPlayerTracks,
  defaultFocusPlayerId,
  frameIndexAtTick,
  interpolateReplayFrame,
  projectileTrails,
  heatFloors,
  heatSamplesOf,
  playerFocusBounds,
  playerMarkers,
  roundBounds,
  roundEvents,
  sliceReplay,
} from '../../../../domain/map/replayModel';
import { mapDisplayName } from '../matchModel';
import type { MatchViewModule, MatchViewProps } from '../viewContract';
import { matchHighlights } from './highlightModel';
import { ReplayInspector } from './replayInspector';
import {
  ReplayRangeProvider,
  resolveMarkedClipRange,
  useReplayClipRange,
} from './replayRangeContext';
import { ReplayStage } from './replayStage';
import { ReplayToolbar, type ReplayLayers } from './replayToolbar';
import { ReplayTransportBar } from './replayTransportBar';
import { TICK_URL_THROTTLE_MS, useReplayPlayhead } from './useReplayPlayhead';
import { NotAnalysedState } from './viewChrome';

export { TICK_URL_THROTTLE_MS };

const EMPTY_DISTRIBUTION: HeatDistribution = {
  bins: [],
  gridSize: DEFAULT_HEAT_GRID_SIZE,
  steps: DEFAULT_HEAT_STEPS,
  sampleCount: 0,
  skippedCount: 0,
  minWeight: 0,
  maxWeight: 0,
};

const DEFAULT_LAYERS: ReplayLayers = {
  // Replay starts with the current action; historical overlays are opt-in.
  players: true,
  paths: 'off',
  kills: false,
  heat: false,
  utilities: true,
  bomb: true,
};

function ownsReplayKey(target: EventTarget | null, key: string): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (
    target.closest(
      'input, textarea, select, [contenteditable="true"], [role="dialog"], [role="menu"], [role="listbox"], [data-native-3d-viewport]',
    ) !== null
  ) {
    return true;
  }
  return (
    key === ' ' &&
    target.closest('button, a, [role="button"], [role="checkbox"], [role="radio"]') !== null
  );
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

  const [layers, setLayers] = useState<ReplayLayers>(DEFAULT_LAYERS);
  const [floor, setFloor] = useState<number | null>(null);
  const [show3D, setShow3D] = useState(false);
  const [followPlayer, setFollowPlayer] = useState(false);
  const [sceneMode, setSceneMode] = useState<Scene3DMode>('free');
  const [sceneCutaway, setSceneCutaway] = useState(false);
  const [sceneResetToken, setSceneResetToken] = useState(0);
  const [sceneRendererReady, setSceneRendererReady] = useState(false);
  const {
    clipInTick,
    clipOutTick,
    setClipInTick,
    setClipOutTick,
    inspectorOpen,
    setInspectorOpen,
    clearedPlayer,
    setClearedPlayer,
  } = useReplayClipRange();

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- explicit URL player selection restores focus
    if (context.player !== null) setClearedPlayer(false);
  }, [context.player, setClearedPlayer]);

  const bounds = useMemo(() => roundBounds(analysis.data, context.round), [analysis.data, context.round]);
  const slice = useMemo(() => sliceReplay(replay.data, bounds), [replay.data, bounds]);
  const sceneSlice = useMemo(() => show3D ? sliceReplay(replay.data, null) : null, [replay.data, show3D]);
  const sceneRounds = useMemo(() => analysis.data?.rounds.map((round) => ({
    startTick: round.start_tick, endTick: round.end_tick,
  })), [analysis.data]);
  const orderedRounds = useMemo(
    () => (analysis.data?.rounds ?? []).toSorted((left, right) => left.number - right.number),
    [analysis.data?.rounds],
  );
  const events = useMemo(() => roundEvents(analysis.data, context.round), [analysis.data, context.round]);

  const {
    playing,
    seekRevision,
    rate,
    setRate,
    effectiveTick,
    readLiveTick,
    jumpToTick,
    scrubChange,
    scrubCommit,
    togglePlay,
    seekSeconds,
  } = useReplayPlayhead({
    demoId,
    round: context.round,
    contextTick: context.tick,
    slice,
    updateContext,
    onResetRound: () => {
      setClipInTick(null);
      setClipOutTick(null);
    },
  });
  const frameIndex = slice === null || effectiveTick === null ? -1 : frameIndexAtTick(slice.frames, effectiveTick);

  const presentation = useMemo(() => slice === null || effectiveTick === null ? null : interpolateReplayFrame(slice.frames, effectiveTick, slice.tickRate), [slice, effectiveTick]);
  const markers = useMemo(() => playerMarkers(presentation), [presentation]);
  const utilityTrails = useMemo(() => slice === null || frameIndex < 0 ? [] : projectileTrails(slice.frames, slice.frames[frameIndex]!.tick, slice.tickRate), [slice, frameIndex]);
  const duels = useMemo(
    () => buildEngagements(events, slice?.frames ?? []),
    [events, slice],
  );
  /* The same default the Inspector resolves — unless the user explicitly cleared player focus. */
  const effectivePlayerId = context.player ?? (clearedPlayer ? null : defaultFocusPlayerId(slice, analysis.data?.players ?? []));
  const pathMode = layers.paths === 'selected' && effectivePlayerId === null ? 'off' : layers.paths;
  const paths = useMemo(() => {
    if (show3D || slice === null || frameIndex < 0 || pathMode === 'off') return [];
    // Never join a player's death to the next spawn, even during full-match playback.
    const tick = slice.frames[frameIndex]!.tick;
    const round = orderedRounds.findLast((entry) => entry.start_tick <= tick);
    return buildPlayerTracks(slice.frames, frameIndex, {
      startTick: round?.start_tick,
      playerId: pathMode === 'selected' ? effectivePlayerId : null,
    }).paths;
  }, [show3D, slice, frameIndex, pathMode, effectivePlayerId, orderedRounds]);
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
  const replayReady = !replay.isPending && !analysis.isPending && slice !== null;
  const shortcutRef = useRef({
    replayReady,
    effectiveTick,
    togglePlay,
    setClipInTick,
    setClipOutTick,
  });
  // oxlint-disable-next-line react/refs -- latest-value ref read only inside the window keydown listener
  shortcutRef.current = {
    replayReady,
    effectiveTick,
    togglePlay,
    setClipInTick,
    setClipOutTick,
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
      const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
      if ((key !== ' ' && key !== 'i' && key !== 'o') || ownsReplayKey(event.target, key)) return;
      const state = shortcutRef.current;
      if (!state.replayReady) return;
      if (key === ' ') {
        event.preventDefault();
        state.togglePlay();
        return;
      }
      if (state.effectiveTick === null) return;
      event.preventDefault();
      const rounded = Math.round(state.effectiveTick);
      if (key === 'i') state.setClipInTick(rounded);
      else state.setClipOutTick(rounded);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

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

  const togglePlayer = (playerId: string) => {
    const next = playerId === effectivePlayerId ? null : playerId;
    setClearedPlayer(next === null);
    updateContext({ player: next });
  };

  return (
    <ViewFrame state={status === 'loading' ? 'loading' : status === 'empty' ? 'empty' : 'ready'}>
      <ReplayToolbar
        show3D={show3D}
        onShow3DChange={setShow3D}
        round={context.round}
        orderedRounds={orderedRounds}
        players={analysis.data?.players ?? []}
        effectivePlayerId={effectivePlayerId}
        onSelectRound={(round) => updateContext({ round })}
        onSelectPlayer={(next) => {
          setClearedPlayer(next === null);
          updateContext({ player: next });
        }}
        layers={{ ...layers, paths: pathMode }}
        setLayers={setLayers}
        floors={floors}
        floor={floor}
        onFloorChange={setFloor}
        followPlayer={followPlayer}
        onFollowPlayerChange={setFollowPlayer}
        sceneMode={sceneMode}
        onSceneModeChange={setSceneMode}
        has3DTarget={has3DTarget}
        sceneCutaway={sceneCutaway}
        onSceneCutawayChange={setSceneCutaway}
        sceneRendererReady={sceneRendererReady}
        onSceneReset={() => setSceneResetToken((value) => value + 1)}
        collapsed={collapsed}
        inspectorOpen={inspectorOpen}
        onToggleInspector={() => setInspectorOpen((open) => !open)}
      />
      {/* ── canvas + transport ─────────────────────────────────────────── */}
      <div className="@container flex min-h-0 min-w-0 flex-1 flex-col">
        <ReplayStage
          show3D={show3D}
          layers={{ ...layers, paths: pathMode !== 'off' }}
          heatError={heatError}
          onRetryHeat={() => void heat.refetch()}
          radarPending={radar.isPending}
          overviewTransform={radar.data?.transform}
          radarSrc={radarSrc}
          mapName={mapName}
          label={label}
          status={status}
          markers={markers}
          projectiles={presentation?.projectiles ?? []}
          projectileTrails={utilityTrails}
          seconds={presentation === null || slice === null ? 0 : presentation.tick / slice.tickRate}
          bomb={presentation?.bomb ?? null}
          focusBounds={focusBounds}
          paths={paths}
          engagements={focusedEngagements}
          distribution={distribution}
          effectivePlayerId={effectivePlayerId}
          onTogglePlayer={togglePlayer}
          context={context}
          onSelectEngagement={(engagementId) => {
            const duel = duels.engagements.find((entry) => entry.id === engagementId);
            updateContext(
              { evidence: engagementId, ...(duel === undefined ? {} : { tick: duel.tick }) },
              { replace: true },
            );
            if (duel !== undefined) jumpToTick(duel.tick);
          }}
          replayError={replayError}
          onRetryReplay={() => void replay.refetch()}
          onShowFullMatch={() => updateContext({ round: null })}
          selectedDuel={selectedDuel}
          sceneSlice={slice === null ? null : sceneSlice}
          replaySource={slice !== null && sceneSlice !== null && id !== null ? { kind: 'demo', demoId: id } : null}
          sceneRounds={sceneRounds}
          effectiveTick={effectiveTick}
          readLiveTick={readLiveTick}
          playing={playing}
          playbackRate={rate}
          seekRevision={seekRevision}
          sceneMode={sceneMode}
          onSceneModeChange={setSceneMode}
          sceneCutaway={sceneCutaway}
          onSceneCutawayChange={setSceneCutaway}
          sceneResetToken={sceneResetToken}
          onSceneRendererReadyChange={setSceneRendererReady}
        />

        <ReplayTransportBar
          slice={slice}
          status={status}
          effectiveTick={effectiveTick}
          totalTicks={totalTicks}
          currentTickOffset={currentTickOffset}
          currentSeconds={currentSeconds}
          durationSeconds={durationSeconds}
          playing={playing}
          rate={rate}
          loadingReason={loadingReason}
          markDisabledReason={markDisabledReason}
          createClipDisabledReason={createClipDisabledReason}
          clipInTick={clipInTick}
          clipOutTick={clipOutTick}
          clipInPercent={clipInPercent}
          clipOutPercent={clipOutPercent}
          clipInSeconds={clipInSeconds}
          clipOutSeconds={clipOutSeconds}
          clipRange={clipRange}
          round={context.round}
          effectivePlayerId={effectivePlayerId}
          effectivePlayerName={effectivePlayer?.name ?? null}
          highlight={highlight}
          addToVideo={addToVideo}
          onScrubChange={scrubChange}
          onScrubCommit={scrubCommit}
          onTogglePlay={togglePlay}
          onSeekSeconds={seekSeconds}
          onRateChange={setRate}
          onSetClipIn={setClipInTick}
          onSetClipOut={setClipOutTick}
        />
      </div>
    </ViewFrame>
  );
}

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

export const ReplayView: MatchViewModule = {
  inspectorMode: 'persistent',
  id: 'replay',
  Body: ReplayBody,
  Inspector: ReplayInspector,
  Provider: ReplayRangeProvider,
};
