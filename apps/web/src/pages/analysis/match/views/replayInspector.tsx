import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useMemo, type ReactNode } from 'react';

import { useMatchAnalysis, useMatchReplay } from '../../../../data/match';
import { Skeleton } from '../../../../design/data';
import { Button } from '../../../../design/primitives';
import { formatMillisecondTimecode } from '../../../../design/timeline';
import {
  currentEventId,
  defaultFocusPlayerId,
  replayEventRows,
  roundBounds,
  roundEvents,
  sliceReplay,
  type ReplayEventRow,
} from '../../../../domain/map/replayModel';
import { EvidenceRow, formatWeaponName, type EvidenceItem } from '../../../../domain/match';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchVideoAction, MatchVideoSelection, MatchViewProps } from '../viewContract';
import { highlightSelection, matchHighlights, playerNameIndex } from './highlightModel';
import { killClipSelection } from './killSelection';
import { playerDirectory } from './matchAggregates';
import {
  buildMarkedClipSelection,
  resolveMarkedClipRange,
  useReplayClipRange,
} from './replayRangeContext';

export function ReplayInspector({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
  const id = demoId === '' ? null : demoId;
  const analysis = useMatchAnalysis(id);
  /* The same read the body holds — TanStack dedupes it by key — so the panel
     can resolve the same default focus the body's 选手 select shows. */
  const replay = useMatchReplay(id, { enabled: true });
  const bounds = useMemo(() => roundBounds(analysis.data, context.round), [analysis.data, context.round]);
  const slice = useMemo(() => sliceReplay(replay.data, bounds), [replay.data, bounds]);
  const { clipInTick, clipOutTick, inspectorOpen, clearedPlayer } = useReplayClipRange();
  const focusedPlayerId = context.player ?? (clearedPlayer ? null : defaultFocusPlayerId(slice, analysis.data?.players ?? []));
  const focusedPlayer = analysis.data?.players.find((player) => player.id === focusedPlayerId) ?? null;
  const events = useMemo(() => roundEvents(analysis.data, context.round), [analysis.data, context.round]);
  const rows = useMemo(() => replayEventRows(events), [events]);
  const current = currentEventId(rows, context.tick);
  const tickRate = slice?.tickRate ?? analysis.data?.tick_rate;
  const names = playerNameIndex(analysis.data);
  const directory = useMemo(() => playerDirectory(analysis.data?.players ?? []), [analysis.data?.players]);
  const highlight = matchHighlights(analysis.data).find((entry) => entry.id === context.highlight) ?? null;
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
  } else if (context.round !== null && focusedPlayerId !== null && bounds !== null && bounds.endTick > bounds.startTick) {
    inspectorSelection = {
      round: context.round,
      playerId: focusedPlayerId,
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
            {rows.map((row) => {
              const killer = row.wireKind === 'kill' && row.actor !== null
                ? (directory.get(row.actor) ?? null)
                : null;
              const victimName = row.target === null
                ? null
                : (directory.get(row.target)?.name ?? names.get(row.target) ?? row.target);
              const roundRecord = analysis.data?.rounds.find((entry) => entry.number === row.round);
              return (
                <li key={row.id}>
                  <EvidenceRow
                    evidence={toEvidenceItem(row, names)}
                    density="default"
                    {...(tickRate === undefined ? {} : { tickRate })}
                    selected={row.id === current}
                    onLocate={() =>
                      updateContext(
                        {
                          round: row.round,
                          evidence: row.id,
                          tick: row.tick,
                          ...(killer === null ? {} : { player: killer.id }),
                        },
                        { replace: true },
                      )
                    }
                    action={
                      killer !== null ? (
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={addToVideo.disabled}
                          {...(addToVideo.disabledReason === undefined
                            ? {}
                            : { disabledReason: addToVideo.disabledReason })}
                          onClick={() =>
                            addToVideo.onAdd?.(
                              killClipSelection({
                                evidenceId: row.id,
                                round: row.round,
                                tick: row.tick,
                                tickRate: tickRate ?? 64,
                                killerId: killer.id,
                                killerName: killer.name,
                                victimName,
                                weapon: row.weapon,
                                roundStartTick: roundRecord?.start_tick,
                                roundEndTick: roundRecord?.end_tick,
                              }),
                            )
                          }
                        >
                          <Trans>加入作品</Trans>
                        </Button>
                      ) : undefined
                    }
                  />
                </li>
              );
            })}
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
