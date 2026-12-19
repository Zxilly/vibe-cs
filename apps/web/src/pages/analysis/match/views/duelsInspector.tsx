import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';

import { useMatchAnalysis } from '../../../../data/match';
import { Button } from '../../../../design/primitives';
import { formatTickTimecode, formatWeaponName } from '../../../../domain/match';
import type { AnalysisWorkspace } from '../../../../shared/desktop/viewModels';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchViewProps } from '../viewContract';
import {
  duelMatrix,
  matchupsAgainst,
  pairKills,
  rosterIndex,
  type DuelMatrix,
  type RosterEntry,
} from './duelsModel';
import { PairKillList } from './duelsTables';
import { killClipSelection } from './killSelection';
import { openingEvidence } from './openingEvidence';
import { formatFixed, NO_VALUE } from './playersModel';

export const NO_ROUNDS: AnalysisWorkspace['rounds'] = [];

export type DuelMode = 'matrix' | 'opening';

export interface DuelsSharedState {
  readonly provided: boolean;
  readonly mode: DuelMode;
  readonly setMode: (next: DuelMode) => void;
  readonly opponentId: string | null;
  readonly setOpponentId: (next: string | null) => void;
  readonly rowTeamOverride: 'A' | 'B' | null;
  readonly setRowTeamOverride: (next: 'A' | 'B' | null) => void;
}

const NO_DUELS_STATE: DuelsSharedState = {
  provided: false,
  mode: 'matrix',
  setMode: () => undefined,
  opponentId: null,
  setOpponentId: () => undefined,
  rowTeamOverride: null,
  setRowTeamOverride: () => undefined,
};

const DuelsContext = createContext<DuelsSharedState>(NO_DUELS_STATE);

export function DuelsProvider({ children }: { readonly children: ReactNode }) {
  const [mode, setMode] = useState<DuelMode>('matrix');
  const [opponentId, setOpponentId] = useState<string | null>(null);
  const [rowTeamOverride, setRowTeamOverride] = useState<'A' | 'B' | null>(null);
  const value = useMemo<DuelsSharedState>(
    () => ({ provided: true, mode, setMode, opponentId, setOpponentId, rowTeamOverride, setRowTeamOverride }),
    [mode, opponentId, rowTeamOverride],
  );
  return <DuelsContext.Provider value={value}>{children}</DuelsContext.Provider>;
}

export function useDuelsState(): DuelsSharedState {
  const shared = useContext(DuelsContext);
  const [localMode, setLocalMode] = useState<DuelMode>('matrix');
  const [localOpponent, setLocalOpponent] = useState<string | null>(null);
  const [localRowTeam, setLocalRowTeam] = useState<'A' | 'B' | null>(null);
  return shared.provided
    ? shared
    : {
        provided: false,
        mode: localMode,
        setMode: setLocalMode,
        opponentId: localOpponent,
        setOpponentId: setLocalOpponent,
        rowTeamOverride: localRowTeam,
        setRowTeamOverride: setLocalRowTeam,
      };
}

export function strongestMatrixPair(matrix: DuelMatrix): {
  readonly playerId: string;
  readonly opponentId: string;
} | null {
  let strongest: { playerId: string; opponentId: string; kills: number } | null = null;
  for (const row of matrix.rows) {
    for (const cell of row.cells) {
      if (cell.kills <= 0 || (strongest !== null && cell.kills <= strongest.kills)) continue;
      strongest = {
        playerId: row.player.id,
        opponentId: cell.opponent.id,
        kills: cell.kills,
      };
    }
  }
  return strongest;
}

/**
 * A sub-panel head. The artboard draws it at 32px; `--h-thead` (34) is the §3.4
 * token for a header strip above rows, which is the 2px fold `DataTable` already
 * signed off on, so no bare 32 is written down.
 */
function PanelHead({ children }: { readonly children: ReactNode }) {
  return (
    <div className="flex h-[var(--h-thead)] flex-none items-center border-b border-divider px-2.5 font-heading text-xs tracking-widest text-neutral-700">
      {children}
    </div>
  );
}

export interface DuelSummaryProps {
  readonly analysis: AnalysisWorkspace;
  readonly playerId: string;
  readonly index: ReadonlyMap<string, RosterEntry>;
}

/** The selected player's duel totals — measured fields only, no derived score. */
export function DuelSummary({ analysis, playerId, index }: DuelSummaryProps) {
  const matchups = matchupsAgainst(analysis.insights, playerId, index);
  const kills = matchups.reduce((total, matchup) => total + matchup.kills, 0);
  const deaths = matchups.reduce((total, matchup) => total + matchup.deaths, 0);
  const headshots = matchups.reduce((total, matchup) => total + matchup.headshot_kills, 0);
  const dealt = matchups.reduce((total, matchup) => total + matchup.damage_dealt, 0);
  const taken = matchups.reduce((total, matchup) => total + matchup.damage_taken, 0);

  return (
    <div data-duel-summary={playerId} className="flex flex-col gap-3.5">
      <dl className="grid grid-cols-2 gap-px border border-divider bg-divider">
        <SummaryCell label={<Trans>对位击杀</Trans>} value={formatFixed(kills, 0)} />
        <SummaryCell label={<Trans>对位死亡</Trans>} value={formatFixed(deaths, 0)} />
        <SummaryCell label={<Trans>爆头击杀</Trans>} value={formatFixed(headshots, 0)} />
        <SummaryCell label={<Trans>伤害 出 / 入</Trans>} value={`${formatFixed(dealt, 0)} / ${formatFixed(taken, 0)}`} />
      </dl>
      <section className="flex flex-col border border-divider">
        <PanelHead>
          <Trans>逐个对手</Trans>
        </PanelHead>
        {matchups.length === 0 ? (
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>这份分析没有这名选手的对位记录。</Trans>
          </p>
        ) : (
          <ul className="list-none">
            {matchups.map((matchup) => (
              <li
                key={matchup.opponent_id}
                className="flex h-[var(--h-row-compact)] items-center gap-3 border-b border-divider px-2.5 text-sm"
              >
                <span className="min-w-0 flex-1 truncate">
                  {index.get(matchup.opponent_id)?.name ?? matchup.opponent_id}
                </span>
                <span className="flex-none font-mono text-xs">
                  <Trans>
                    {matchup.kills} 杀 / {matchup.deaths} 死
                  </Trans>
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}

function SummaryCell({ label, value }: { readonly label: ReactNode; readonly value: string }) {
  return (
    <div className="bg-bg px-3 py-2.5">
      <dt className="text-xs text-neutral-600">{label}</dt>
      <dd className="font-mono text-lg">{value}</dd>
    </div>
  );
}

export function DuelsInspector({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
  const analysis = useMatchAnalysis(demoId === '' ? null : demoId);
  const { mode, opponentId, setOpponentId, rowTeamOverride } = useDuelsState();
  const index = useMemo(() => rosterIndex(analysis.data), [analysis.data]);
  const rowTeam = rowTeamOverride ?? (context.player === null ? 'A' : (index.get(context.player)?.team ?? 'A'));
  const defaultPair = useMemo(
    () => strongestMatrixPair(duelMatrix(analysis.data, rowTeam)),
    [analysis.data, rowTeam],
  );
  const opening = useMemo(
    () => openingEvidence(analysis.data?.rounds ?? NO_ROUNDS, analysis.data?.players ?? []),
    [analysis.data],
  );

  const duelDisabledAction = !addToVideo.disabled
    ? {
        ...addToVideo,
        disabled: true,
        disabledReason: t`对位统计没有时间选段，请点「定位」到 2D 回放中选段后再加入作品`,
      }
    : addToVideo;

  if (mode === 'opening' && analysis.data !== undefined) {
    const selectedDuel = opening.duels.find((duel) => duel.round === context.round) ?? opening.duels[0];
    if (selectedDuel !== undefined) {
      const killerName = index.get(selectedDuel.killerId)?.name ?? selectedDuel.killerId;
      const victimName = index.get(selectedDuel.victimId)?.name ?? selectedDuel.victimId;
      const roundRecord = analysis.data.rounds.find((entry) => entry.number === selectedDuel.round);
      return (
        <MatchInspectorPanel
          title={<Trans>首杀 · 第 {selectedDuel.round} 回合</Trans>}
          summary={`${killerName} → ${victimName}`}
          addToVideo={addToVideo}
          addLabel={<Trans>把这次首杀加入作品</Trans>}
          selection={killClipSelection({
            evidenceId: selectedDuel.eventId,
            round: selectedDuel.round,
            tick: selectedDuel.tick,
            tickRate: analysis.data.tick_rate,
            killerId: selectedDuel.killerId,
            killerName,
            victimName,
            weapon: selectedDuel.weapon,
            roundStartTick: roundRecord?.start_tick,
            roundEndTick: roundRecord?.end_tick,
          })}
          collapsed={collapsed}
          secondaryActions={
            <>
              <Button
                variant="secondary"
                size="sm"
                grow
                onClick={() => updateContext({ view: 'replay', round: selectedDuel.round, tick: selectedDuel.tick, player: selectedDuel.killerId })}
              >
                <Trans>2D 回放</Trans>
              </Button>
              <Button
                variant="secondary"
                size="sm"
                grow
                onClick={() => updateContext({ view: 'rounds', round: selectedDuel.round, tick: selectedDuel.tick })}
              >
                <Trans>回合详情</Trans>
              </Button>
            </>
          }
        >
          <div data-opening-duel-detail={selectedDuel.round} className="flex flex-col gap-3">
            <h3 className="font-heading text-xl">{killerName} → {victimName}</h3>
            <dl className="grid grid-cols-2 gap-px border border-divider bg-divider">
              <SummaryCell label={<Trans>回合</Trans>} value={`R${String(selectedDuel.round)}`} />
              <SummaryCell label={<Trans>时间码</Trans>} value={formatTickTimecode(selectedDuel.tick, analysis.data.tick_rate)} />
              <SummaryCell label={<Trans>武器</Trans>} value={selectedDuel.weapon === null ? NO_VALUE : formatWeaponName(selectedDuel.weapon)} />
              <SummaryCell label={<Trans>标记</Trans>} value={selectedDuel.headshot ? t`爆头` : selectedDuel.penetrated ? t`穿墙` : NO_VALUE} />
            </dl>
          </div>
        </MatchInspectorPanel>
      );
    }
  }

  const effectivePlayerId = context.player ?? defaultPair?.playerId ?? null;
  const player = effectivePlayerId === null ? undefined : index.get(effectivePlayerId);
  const effectiveOpponentId = opponentId
    ?? (context.player === null && defaultPair !== null ? defaultPair.opponentId : null);
  const opponent = effectiveOpponentId === null ? undefined : index.get(effectiveOpponentId);

  if (player === undefined || analysis.data === undefined) {
    return (
      <MatchInspectorPanel
        title={<Trans>选中项</Trans>}
        summary={<Trans>未选中任何对位</Trans>}
        addToVideo={duelDisabledAction}
        hideAddAction
        collapsed={collapsed}
      >
        <p className="text-base leading-normal text-neutral-700">
          <Trans>选择一组对位查看交手记录。</Trans>
        </p>
      </MatchInspectorPanel>
    );
  }

  return (
    <MatchInspectorPanel
      title={
        opponent === undefined
          ? <Trans>选中：{player.name}</Trans>
          : <Trans>选中：{player.name} → {opponent.name}</Trans>
      }
      summary={
        opponent === undefined
          ? player.name
          : `${player.name} → ${opponent.name}`
      }
      addToVideo={duelDisabledAction}
      hideAddAction
      collapsed={collapsed}
      secondaryActions={
        <>
          <Button variant="secondary" size="sm" grow onClick={() => updateContext({ view: 'replay', player: player.id })}>
            <Trans>2D 回放</Trans>
          </Button>
          <Button variant="secondary" size="sm" grow onClick={() => updateContext({ view: 'players', player: player.id })}>
            <Trans>单场记分板</Trans>
          </Button>
        </>
      }
    >
      {opponent === undefined ? (
        <DuelSummary analysis={analysis.data} playerId={player.id} index={index} />
      ) : (
        <PairKillList
          killerName={player.name}
          victimName={opponent.name}
          kills={pairKills(analysis.data.rounds, player.id, opponent.id)}
          tickRate={analysis.data.tick_rate}
          onLocate={(kill) =>
            updateContext({ view: 'replay', round: kill.round, tick: kill.tick, player: player.id })
          }
          addToVideo={addToVideo}
          onAddKill={(kill) => {
            const roundRecord = analysis.data.rounds.find((entry) => entry.number === kill.round);
            addToVideo.onAdd?.(
              killClipSelection({
                evidenceId: kill.eventId,
                round: kill.round,
                tick: kill.tick,
                tickRate: analysis.data.tick_rate,
                killerId: player.id,
                killerName: player.name,
                victimName: opponent.name,
                weapon: kill.weapon,
                roundStartTick: roundRecord?.start_tick,
                roundEndTick: roundRecord?.end_tick,
              }),
            );
          }}
          onBack={() => {
            setOpponentId(null);
            if (context.player === null) updateContext({ player: player.id });
          }}
        />
      )}
    </MatchInspectorPanel>
  );
}
