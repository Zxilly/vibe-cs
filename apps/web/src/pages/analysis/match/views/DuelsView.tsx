/*
 * pages/match/views — 对位 (`?view=duels`).
 *
 * 「补齐 · 比赛工作区子视图 · 对位 · 首杀对决」. The artboard's caption fixes the
 * shape: 「单元格＝行方对列方的击杀数，点开进入证据列表」, behind a segmented
 * control that swaps the whole board between 对位矩阵 and 首杀对决.
 *
 * ── The artboard asks for a table *and* a picture; only the table is real ──
 *
 * Beside the matrix the artboard draws a 「首杀方向」 plate with three engagement
 * axes on a blueprint grid, and `domain/map/EngagementLayer` renders exactly
 * that. It is not drawn here, and the reason is not effort: an `Engagement`
 * needs an attacker point and a victim point, and `TimelineEvent` carries one
 * `position` with nothing on the wire saying whose it is. `describeEngagement`
 * would then print a bearing and a distance measured against a coordinate
 * nobody sent — a fabricated measurement wearing the legend 「经击杀验证的交战
 * 轴」. So the spatial half is reported as a contract gap and the view ships the
 * two tables, which are fully backed.
 *
 * That also settles §10.3 gap 1 for this view by removing the question: with no
 * layer, the markup this view emits is bounded by the matrix (5 × 5 cells plus
 * a total column) and by one table of at most `LONG_OVERTIME_ROUNDS` rows. No
 * sampling strategy is needed because nothing here is unbounded; the density
 * test pins both counts.
 *
 * ── One selection, and the one the URL cannot hold ────────────────────────
 *
 * Picking a cell means picking a *pair*, and §4.4 gives the address one
 * `player` parameter. The row player therefore goes into the URL — where every
 * other view reads it — and the opponent is view-local state, documented here
 * and reported as a gap rather than smuggled into `?evidence=`, which names a
 * piece of evidence and not a person. Consequence, stated plainly: a copied
 * link restores 「Kael」, not 「Kael → Sable」.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useMemo } from 'react';

import { Empty } from '../../../../design/data';
import { Button, Seg } from '../../../../design/primitives';
import type { MatchViewModule, MatchViewProps } from '../viewContract';
import {
  duelMatrix,
  matchupsAgainst,
  pairKills,
  rosterIndex,
} from './duelsModel';
import {
  DuelsInspector,
  DuelsProvider,
  DuelSummary,
  NO_ROUNDS,
  strongestMatrixPair,
  useDuelsState,
  type DuelSummaryProps,
} from './duelsInspector';
import {
  DuelMatrixTable,
  MatchupList,
  OpeningDuelTable,
  PairKillList,
  type DuelMatrixTableProps,
  type MatchupListProps,
  type OpeningDuelTableProps,
  type PairKillListProps,
} from './duelsTables';
import { openingEvidence } from './openingEvidence';
import { killClipSelection } from './killSelection';
import { teamNames } from './playersModel';
import { SelectedRoundLine, useAnalysisGate, ViewFrame, ViewPanel } from './viewChrome';

export {
  DuelMatrixTable,
  DuelSummary,
  MatchupList,
  OpeningDuelTable,
  PairKillList,
  type DuelMatrixTableProps,
  type DuelSummaryProps,
  type MatchupListProps,
  type OpeningDuelTableProps,
  type PairKillListProps,
};

function DuelsBody({ demoId, context, updateContext, addToVideo }: MatchViewProps) {
  const gate = useAnalysisGate(demoId);
  const { mode, setMode, opponentId, setOpponentId, rowTeamOverride, setRowTeamOverride } = useDuelsState();

  const index = useMemo(() => rosterIndex(gate.analysis), [gate.analysis]);
  const names = useMemo(() => teamNames(gate.analysis), [gate.analysis]);
  /* The row axis follows the focused player's side unless the user explicitly swapped axes. */
  const rowTeam = rowTeamOverride ?? (context.player === null ? 'A' : (index.get(context.player)?.team ?? 'A'));
  const matrix = useMemo(() => duelMatrix(gate.analysis, rowTeam), [gate.analysis, rowTeam]);
  const defaultPair = useMemo(() => strongestMatrixPair(matrix), [matrix]);
  const rounds = gate.analysis?.rounds ?? NO_ROUNDS;
  const opening = useMemo(() => openingEvidence(rounds, gate.analysis?.players ?? []), [rounds, gate.analysis?.players]);
  const duels = opening.duels;

  const availability = gate.analysis?.insights?.availability.matchups;
  const matchupsUnavailable = availability !== undefined && !availability.available;
  /* The service's own English sentence, or `null`. Computed once so the JSX
     below does not have to re-narrow an optional through two levels. */
  const unavailableReason =
    matchupsUnavailable && availability.reason !== null && availability.reason.trim() !== ''
      ? availability.reason
      : null;

  const selectPlayer = (playerId: string) => {
    setOpponentId(null);
    setRowTeamOverride(null);
    updateContext({ player: playerId });
  };
  const selectPair = (playerId: string, nextOpponentId: string) => {
    setOpponentId(nextOpponentId);
    setRowTeamOverride(null);
    if (playerId !== context.player) updateContext({ player: playerId });
  };
  const swapAxes = () => {
    const nextTeam = rowTeam === 'A' ? 'B' : 'A';
    setRowTeamOverride(nextTeam);
    setOpponentId(null);
    if (context.player !== null) updateContext({ player: null });
  };

  const effectivePlayerId = context.player ?? defaultPair?.playerId ?? null;
  const activeOpponent = opponentId
    ?? (context.player === null ? defaultPair?.opponentId ?? null : null);
  const killerName =
    effectivePlayerId === null ? '' : (index.get(effectivePlayerId)?.name ?? effectivePlayerId);
  const victimName =
    activeOpponent === null ? '' : (index.get(activeOpponent)?.name ?? activeOpponent);

  const noMatrix = matchupsUnavailable || matrix.rows.length === 0 || matrix.columns.length === 0;

  return (
    <ViewFrame view="duels" state={gate.state}>
      <ViewPanel
        id="duels"
        title={<Trans>对位</Trans>}
        hint={
          mode === 'matrix' ? (
            <Trans>单元格＝行方对列方的击杀数，点开进入这一对的交手</Trans>
          ) : gate.analysis === undefined ? undefined : opening.unattributed > 0 ? (
            <Trans>{duels.length} 个回合有可归属的首杀 · {opening.unattributed} 个回合无法核实</Trans>
          ) : (
            <Trans>共 {duels.length} 个回合有可归属的首杀</Trans>
          )
        }
        actions={
          <>
            {mode === 'matrix' && !noMatrix ? (
              <Button variant="secondary" size="sm" onClick={swapAxes}>
                <Trans>切换行/列队伍</Trans>
              </Button>
            ) : null}
            <Seg
              name="match-duels-mode"
              value={mode}
              onChange={setMode}
              aria-label={t`对位视图`}
              options={[
                { value: 'matrix', label: <Trans>对位矩阵</Trans> },
                { value: 'opening', label: <Trans>首杀对决</Trans> },
              ]}
            />
          </>
        }
      >
        {gate.fallback ??
          (mode === 'matrix' ? (
            noMatrix ? (
              <Empty
                className="m-3.5"
                headingLevel={3}
                title={<Trans>没有可用的对位数据</Trans>}
                actions={
                  <Button variant="secondary" onClick={() => setMode('opening')}>
                    <Trans>改看首杀对决</Trans>
                  </Button>
                }
              />
            ) : (
              <DuelMatrixTable
                matrix={matrix}
                rowTeamName={rowTeam === 'A' ? names.A : names.B}
                columnTeamName={rowTeam === 'A' ? names.B : names.A}
                activePlayerId={effectivePlayerId}
                activeOpponentId={activeOpponent}
                onSelectPlayer={selectPlayer}
                onSelectPair={selectPair}
              />
            )
          ) : duels.length === 0 ? (
            <Empty
              className="m-3.5"
              headingLevel={3}
              title={<Trans>没有可归属的首杀</Trans>}
              description={
                opening.rounds > 0 ? (
                  <Trans>首杀事件缺少选手信息，无法显示对位。</Trans>
                ) : (
                  <Trans>这份分析没有逐条击杀事件，首杀要靠事件流才能推出来。</Trans>
                )
              }
              actions={
                <Button variant="secondary" onClick={() => setMode('matrix')}>
                  <Trans>改看对位矩阵</Trans>
                </Button>
              }
            />
          ) : (
            <OpeningDuelTable
              duels={duels}
              index={index}
              tickRate={gate.tickRate}
              activeRound={context.round}
              onSelectRound={(duel) => updateContext({ round: duel.round, tick: duel.tick })}
              onLocate={(duel) =>
                updateContext({ view: 'replay', round: duel.round, tick: duel.tick, player: duel.killerId })
              }
              addToVideo={addToVideo}
              onAddDuel={(duel) => {
                const roundRecord = rounds.find((entry) => entry.number === duel.round);
                addToVideo.onAdd?.(
                  killClipSelection({
                    evidenceId: duel.eventId,
                    round: duel.round,
                    tick: duel.tick,
                    tickRate: gate.tickRate,
                    killerId: duel.killerId,
                    killerName: index.get(duel.killerId)?.name ?? null,
                    victimName: index.get(duel.victimId)?.name ?? null,
                    weapon: duel.weapon,
                    roundStartTick: roundRecord?.start_tick,
                    roundEndTick: roundRecord?.end_tick,
                  }),
                );
              }}
            />
          ))}

        {unavailableReason === null ? null : (
          <p className="border-t border-divider px-3.5 py-2.5 text-base leading-normal text-neutral-600">
            {/* The service's own English sentence, kept verbatim under the
                authored Chinese above so a bug report can quote it. */}
            <Trans>说明：{unavailableReason}</Trans>
          </p>
        )}
      </ViewPanel>

      {/* The pair panel is its own block, as the artboard draws it: the matrix
          answers 「谁压制谁」 and this answers 「那七次发生在哪些回合」. */}
      {gate.fallback !== null || mode !== 'matrix' || noMatrix ? null : effectivePlayerId === null ? (
        <p className="text-base leading-normal text-neutral-600">
          <Trans>点一个单元格看这一对的每一次交手，点行首看这名选手的全部对位。</Trans>
        </p>
      ) : activeOpponent === null ? (
        <ViewPanel id="duel-matchups" title={<Trans>{killerName} 的对位</Trans>}>
          <MatchupList
            matchups={matchupsAgainst(gate.analysis?.insights, effectivePlayerId, index)}
            index={index}
            activeOpponentId={activeOpponent}
            onSelectOpponent={(next) => setOpponentId(next)}
          />
        </ViewPanel>
      ) : (
        <PairKillList
          killerName={killerName}
          victimName={victimName}
          kills={pairKills(rounds, effectivePlayerId, activeOpponent)}
          tickRate={gate.tickRate}
          onLocate={(kill) =>
            updateContext({ view: 'replay', round: kill.round, tick: kill.tick, player: effectivePlayerId })
          }
          addToVideo={addToVideo}
          onAddKill={(kill) => {
            const roundRecord = rounds.find((entry) => entry.number === kill.round);
            addToVideo.onAdd?.(
              killClipSelection({
                evidenceId: kill.eventId,
                round: kill.round,
                tick: kill.tick,
                tickRate: gate.tickRate,
                killerId: effectivePlayerId,
                killerName: killerName === '' ? null : killerName,
                victimName: victimName === '' ? null : victimName,
                weapon: kill.weapon,
                roundStartTick: roundRecord?.start_tick,
                roundEndTick: roundRecord?.end_tick,
              }),
            );
          }}
          onBack={() => {
            setOpponentId(null);
            if (context.player === null && effectivePlayerId !== null) {
              updateContext({ player: effectivePlayerId });
            }
          }}
        />
      )}

      <SelectedRoundLine round={context.round} />
    </ViewFrame>
  );
}

export const DuelsView: MatchViewModule = {
  id: 'duels',
  inspectorMode: 'persistent',
  Body: DuelsBody,
  Inspector: DuelsInspector,
  Provider: DuelsProvider,
};
