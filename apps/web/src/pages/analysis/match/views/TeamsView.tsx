/*
 * pages/match/views — 队伍 (`?view=teams`).
 *
 * §7 creates this view and the supplement artboard's merge table names it
 * 「队伍（阵营 · 经济 · 回合）」 with the disposition 「三套团队工作区合成一个子视图，
 * 同时接管 /lineups，为将来的持久队伍页留位置」. **No artboard draws it**, so the
 * three blocks below are derived from that title plus the language the rest of
 * the workspace already speaks, and each one says where it comes from:
 *
 *   阵营      one panel per team, each a roster table in the columns 「03 比赛
 *             工作区」's 记分板 draws (选手 / K / D / A / K/D / ADR / HS%). Picking
 *             a row focuses that player — the §4.4 `player` parameter, the same
 *             one the context bar's chip clears.
 *   经济      `insights.round_economy`, one row per round. See below: it is
 *             **by side**, and the table says so.
 *   回合      how each team's rounds ended, from `RoundEndReason`. This is the
 *             one block that is per-team all the way down, because a round's
 *             winner is the only per-team fact the round record carries.
 *
 * ── Scoped to this match, and that is the point ──────────────────────────
 *
 * §7 retires `/lineups` without a redirect, and `data/match.ts` gap 4 records
 * why the takeover is not reachable yet: `listLineups` is a cross-match
 * directory keyed by a lineup id nothing maps a demo onto. So this view is built
 * from this match's own `teams` / `players` / `insights` and claims nothing
 * about a persistent team. When the mapping lands, this is where the link to it
 * goes.
 *
 * ── 经济 is by side, not by team ─────────────────────────────────────────
 *
 * `RoundEconomyInsightRecord.teams[].team` is `'CT'` / `'T'`, and the analyser
 * says why on the line that builds it: 「A player's side changes at halftime.
 * Only the team carried by this purchase event is valid for a per-round side
 * total.」 Joining those onto Aurora and Meridian needs a per-round side
 * assignment that is not on the wire. The table therefore keeps the side
 * labelling and states it in its own head, rather than picking a half boundary
 * and attributing half the match to the wrong team. `economyModel.ts` carries
 * the full reasoning, including why a total spend is `null` rather than low.
 *
 * ── Fields the artboard's 记分板 has and this one omits ──────────────────
 *
 * 首杀 / 残局 / 高光 are three of the artboard's scoreboard columns.
 * `PlayerAnalysis` carries none of them, and only 高光 is derivable at all
 * (count the candidates whose `player_id` matches). It is offered; the other two
 * are omitted rather than rendered as 0 — the rule from the previous phases.
 */

import { msg, t } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { DataTable, Empty, type DataTableColumn } from '../../../../design/data';
import { Button, Badge, cn } from '../../../../design/primitives';
import {
  TEAM_SIDE,
  type TeamSide,
} from '../../../../domain/match';
import type { AnalysisWorkspace, PlayerAnalysis } from '../../../../shared/desktop/viewModels';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchContextPatch } from '../workspaceContext';
import type { MatchViewModule, MatchViewProps } from '../viewContract';
import {
  playerDirectory,
  rosters,
  teamNames,
  type TeamKey,
} from './matchAggregates';
import { highlightSelection, matchHighlights } from './highlightModel';
import {
  EconomyPanel,
  RoundOutcomePanel,
  type EconomyPanelProps,
  type RoundOutcomePanelProps,
} from './teamsEconomyPanels';
import { SelectedRoundLine, useAnalysisGate, ViewFrame, ViewPanel } from './viewChrome';

export {
  EconomyPanel,
  RoundOutcomePanel,
  type EconomyPanelProps,
  type RoundOutcomePanelProps,
};

/* ── formatting ──────────────────────────────────────────────────────────── */

/** 「1.93」 — two decimals, the precision the artboard's K/D column prints. */
function ratio(value: number): string {
  return Number.isFinite(value) ? value.toFixed(2) : '—';
}

/** 「98.4」 — one decimal, as ADR is printed everywhere in this product. */
function adr(value: number): string {
  return Number.isFinite(value) ? value.toFixed(1) : '—';
}

/** 「62%」 from the 0…1 fraction the wire sends (`headshots ÷ kills`). */
function percent(fraction: number): string {
  return Number.isFinite(fraction) ? `${Math.round(fraction * 100)}%` : '—';
}


/* ── one team ────────────────────────────────────────────────────────────── */

export interface TeamRosterPanelProps {
  readonly team: TeamKey;
  readonly name: ReactNode;
  /** The side this team is on *now*; sides swap, so it is not an identity. */
  readonly side: TeamSide | undefined;
  readonly score: number | null;
  readonly players: readonly PlayerAnalysis[];
  /** Highlight candidates per player id — the one artboard column that survives. */
  readonly highlightsByPlayer: ReadonlyMap<string, number>;
  /** Whether the highlight pass found anything in this *match*; see `TeamsPanels`. */
  readonly showHighlights: boolean;
  readonly selectedPlayer: string | null;
  readonly onUpdateContext: (patch: MatchContextPatch) => void;
}

export function TeamRosterPanel({
  team,
  name,
  side,
  score,
  players,
  highlightsByPlayer,
  showHighlights,
  selectedPlayer,
  onUpdateContext,
}: TeamRosterPanelProps) {
  const { i18n } = useLingui();

  const columns: DataTableColumn<PlayerAnalysis>[] = [
    {
      id: 'name',
      header: <Trans>选手</Trans>,
      truncate: true,
      hideable: false,
      cell: (player) => player.name,
    },
    { id: 'kills', header: <Trans>K</Trans>, variant: 'numeric', width: '3.5rem', cell: (p) => p.kills },
    { id: 'deaths', header: <Trans>D</Trans>, variant: 'numeric', width: '3.5rem', cell: (p) => p.deaths },
    { id: 'assists', header: <Trans>A</Trans>, variant: 'numeric', width: '3.5rem', cell: (p) => p.assists },
    {
      id: 'kd',
      header: <Trans>K/D</Trans>,
      variant: 'numeric',
      width: '4.5rem',
      cell: (p) => ratio(p.kill_death_ratio),
    },
    { id: 'adr', header: <Trans>ADR</Trans>, variant: 'numeric', width: '4.5rem', cell: (p) => adr(p.adr) },
    {
      id: 'hs',
      header: <Trans>爆头率</Trans>,
      variant: 'numeric',
      width: '4.5rem',
      cell: (p) => percent(p.headshot_rate),
    },
  ];

  /* The column only exists when the highlight pass produced something for the
     match. A column of zeros beside a real scoreboard reads as a claim that
     nobody had a highlight, which is not the same as 「没有跑高光检出」 — but
     the pass runs once for the whole match, so the decision is the match's,
     not each team's: two stacked tables with different columns put K/D/A on
     different x, and a team whose column is missing while the other team's
     is there reads as a team the detector skipped. */
  if (showHighlights) {
    columns.push({
      id: 'highlights',
      header: <Trans>高光</Trans>,
      variant: 'numeric',
      width: '4rem',
      cell: (player) => highlightsByPlayer.get(player.id) ?? 0,
    });
  }

  return (
    <ViewPanel
      id={`team-${team}`}
      title={name}
      hint={
        <span className="flex items-center gap-2">
          {side === undefined ? null : (() => {
            const meta = TEAM_SIDE[side];
            const Icon = meta.icon;
            return (
              <span
                data-team-side={side}
                className={cn(
                  'inline-flex items-center gap-1 rounded-sm border px-1.5 py-0.5 text-xs font-medium',
                  side === 'ct'
                    ? 'border-accent-300 bg-accent-100 text-accent-800'
                    : 'border-warn-border bg-warn-surface text-warn-text',
                )}
              >
                <Icon size={11} strokeWidth={1.5} aria-hidden="true" />
                <span>{meta.abbreviation}</span>
                <span className="sr-only">{i18n._(meta.label)}</span>
              </span>
            );
          })()}
          {score === null ? null : (
            <span className="font-mono tabular-nums">
              <Trans>{score} 回合</Trans>
            </span>
          )}
        </span>
      }
    >
      <DataTable
        caption={<Trans>队伍名单与本场数据</Trans>}
        columns={columns}
        rows={players}
        rowId={(player) => player.id}
        rowLabel={(player) => player.name}
        activeRowId={selectedPlayer}
        onRowActivate={(id) => onUpdateContext({ player: id })}
        empty={
          <Empty
            headingLevel={3}
            className="border-0"
            title={<Trans>这一队没有选手记录</Trans>}
            description={<Trans>这场分析里没有属于这一队的选手。</Trans>}
            actions={
              <Button variant="secondary" onClick={() => onUpdateContext({ view: 'overview' })}>
                <Trans>回到概览</Trans>
              </Button>
            }
          />
        }
      />
    </ViewPanel>
  );
}

/* ── the body ────────────────────────────────────────────────────────────── */

export interface TeamsPanelsProps {
  readonly analysis: AnalysisWorkspace;
  readonly selectedPlayer: string | null;
  readonly selectedRound: number | null;
  readonly onUpdateContext: (patch: MatchContextPatch) => void;
}

export function TeamsPanels({
  analysis,
  selectedPlayer,
  selectedRound,
  onUpdateContext,
}: TeamsPanelsProps) {
  const names = teamNames(analysis);
  const teamAName = names.a === '' ? <Trans>队伍 A</Trans> : names.a;
  const teamBName = names.b === '' ? <Trans>队伍 B</Trans> : names.b;
  const roster = rosters(analysis.players);
  const [wireA, wireB] = analysis.teams;

  const highlightsByPlayer = new Map<string, number>();
  for (const highlight of analysis.highlights) {
    highlightsByPlayer.set(
      highlight.player_id,
      (highlightsByPlayer.get(highlight.player_id) ?? 0) + 1,
    );
  }
  /* Decided once for both tables, so their columns share one axis. */
  const showHighlights = analysis.highlights.length > 0;

  return (
    <>
      <TeamRosterPanel
        team="a"
        name={teamAName}
        side={normaliseSide(wireA?.side)}
        score={wireA?.score ?? null}
        players={roster.a}
        highlightsByPlayer={highlightsByPlayer}
        showHighlights={showHighlights}
        selectedPlayer={selectedPlayer}
        onUpdateContext={onUpdateContext}
      />
      <TeamRosterPanel
        team="b"
        name={teamBName}
        side={normaliseSide(wireB?.side)}
        score={wireB?.score ?? null}
        players={roster.b}
        highlightsByPlayer={highlightsByPlayer}
        showHighlights={showHighlights}
        selectedPlayer={selectedPlayer}
        onUpdateContext={onUpdateContext}
      />
      <EconomyPanel
        analysis={analysis}
        teamAName={teamAName}
        teamBName={teamBName}
        selectedRound={selectedRound}
        onUpdateContext={onUpdateContext}
      />
      <RoundOutcomePanel analysis={analysis} teamAName={teamAName} teamBName={teamBName} />
    </>
  );
}

/**
 * `TeamSummary.side` is free text on the wire (「CT」/「T」/「」). Anything else is
 * dropped rather than guessed — `matchModel.ts` makes the same call, and a badge
 * that says CT for a team that is on T is worse than no badge.
 */
function normaliseSide(side: string | undefined): TeamSide | undefined {
  const key = side?.trim().toLowerCase();
  if (key === 'ct') return 'ct';
  if (key === 't') return 't';
  return undefined;
}

function TeamsBody({ demoId, context, updateContext }: MatchViewProps) {
  const gate = useAnalysisGate(demoId, { layout: 'split' });
  const roster = gate.analysis === undefined ? null : rosters(gate.analysis.players);
  const effectivePlayer = context.player
    ?? roster?.a[0]?.id
    ?? roster?.b[0]?.id
    ?? null;

  return (
    <ViewFrame view="teams" state={gate.state}>
      <SelectedRoundLine round={context.round} />
      {gate.analysis === undefined ? (
        <ViewPanel id="teams" title={<Trans>队伍</Trans>}>
          {gate.fallback}
        </ViewPanel>
      ) : (
        <TeamsPanels
          analysis={gate.analysis}
          selectedPlayer={effectivePlayer}
          selectedRound={context.round}
          onUpdateContext={updateContext}
        />
      )}
    </ViewFrame>
  );
}

/* ── the Inspector ───────────────────────────────────────────────────────── */

const NO_TEAM = msg`未归队`;

function TeamsInspector({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
  const { i18n } = useLingui();
  const gate = useAnalysisGate(demoId);
  const directory =
    gate.analysis === undefined ? null : playerDirectory(gate.analysis.players);
  const roster = gate.analysis === undefined ? null : rosters(gate.analysis.players);
  const effectivePlayer = context.player
    ?? roster?.a[0]?.id
    ?? roster?.b[0]?.id
    ?? null;
  const player = effectivePlayer === null ? undefined : directory?.get(effectivePlayer);

  if (player === undefined) {
    return (
      <MatchInspectorPanel
        title={<Trans>选中项</Trans>}
        summary={<Trans>未选中任何选手</Trans>}
        addToVideo={addToVideo}
        collapsed={collapsed}
      >
        <p className="text-base leading-normal text-neutral-700">
          <Trans>点任一阵容表的一行，这里会显示这名选手的本场数据。</Trans>
        </p>
      </MatchInspectorPanel>
    );
  }

  const names = gate.analysis === undefined ? { a: '', b: '' } : teamNames(gate.analysis);
  const teamName = player.team === 'A' ? names.a : names.b;
  const playerHighlightClips = matchHighlights(gate.analysis)
    .filter((highlight) => highlight.playerId === player.id)
    .map(highlightSelection);
  const highlights = playerHighlightClips.length;
  const teamAddToVideo = highlights === 0 && !addToVideo.disabled
    ? {
        ...addToVideo,
        disabled: true,
        disabledReason: t`这名选手没有检出高光，请到 2D 回放中选段后再加入作品`,
      }
    : addToVideo;

  return (
    <MatchInspectorPanel
      title={<Trans>选中：{player.name}</Trans>}
      summary={<Trans>{player.name} · {player.kills} 杀</Trans>}
      addToVideo={teamAddToVideo}
      addLabel={highlights > 0
        ? <Trans>把这名选手的 {highlights} 条高光加入作品</Trans>
        : <Trans>把这名选手加入作品</Trans>}
      batch={highlights > 0 ? playerHighlightClips : undefined}
      collapsed={collapsed}
      secondaryActions={
        <>
          <Button variant="secondary" size="sm" onClick={() => updateContext({ view: 'players', player: player.id })}>
            <Trans>玩家视图</Trans>
          </Button>
          <Button variant="secondary" size="sm" onClick={() => updateContext({ view: 'duels', player: player.id })}>
            <Trans>对位</Trans>
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        <Badge variant="accent">{teamName === '' ? i18n._(NO_TEAM) : teamName}</Badge>
        <dl className="grid grid-cols-2 gap-x-5 gap-y-3">
          <StatPair label={<Trans>K / D / A</Trans>} value={`${player.kills} / ${player.deaths} / ${player.assists}`} />
          <StatPair label={<Trans>K/D</Trans>} value={ratio(player.kill_death_ratio)} />
          <StatPair label={<Trans>ADR</Trans>} value={adr(player.adr)} />
          <StatPair label={<Trans>爆头率</Trans>} value={percent(player.headshot_rate)} />
          {highlights === 0 ? null : (
            <StatPair label={<Trans>高光候选</Trans>} value={String(highlights)} />
          )}
        </dl>
        {/* 首杀 / 残局 are two more columns of the artboard's 记分板.
            `PlayerAnalysis` carries neither and nothing derives them, so they are
            absent rather than zero. */}
      </div>
    </MatchInspectorPanel>
  );
}

function StatPair({ label, value }: { readonly label: ReactNode; readonly value: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-neutral-600">{label}</dt>
      <dd className="font-mono text-base tabular-nums text-accent-800">{value}</dd>
    </div>
  );
}

export const TeamsView: MatchViewModule = {
  id: 'teams',
  inspectorMode: 'persistent',
  Body: TeamsBody,
  Inspector: TeamsInspector,
};
