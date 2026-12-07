/*
 * pages/match/views — 玩家 (`?view=players`).
 *
 * 「补齐 · 比赛工作区子视图 · 玩家单场分析」, with the same columns the 03 artboard
 * draws on its 记分板. The two halves of the artboard map onto the two halves of
 * a view: the roster with its numbers is the body, and 「按选手浏览这一场」 — the
 * tiles, the weapon breakdown and 这一场的高光 — is the Inspector, because that
 * is where the workspace puts the detail of whatever is selected, and because
 * the selection is `?player=`, which every other view reads too.
 *
 * ── Not the same screen as `/players` ─────────────────────────────────────
 *
 * 「06 玩家目录」 ranks a player across matches out of `PlayerAggregateStats`.
 * This ranks the ten people in *this* match out of `AnalysisWorkspace.players`.
 * The column headers are deliberately the same words as the directory's
 * (`pages/PlayersPage.tsx`) so the two tables read as one product; the records
 * behind them are different and are never mixed.
 *
 * ── Three states ──────────────────────────────────────────────────────────
 *
 * Pending → `TableSkeleton` with a stage name and no invented percentage.
 * A 404 → 「这场还没分析」, which is a state and not an error (`analysisIsMissing`).
 * Anything else → an in-place `Notice` with a retry, per §4.1's
 * `throwOnError: false`.
 *
 * ── Density ───────────────────────────────────────────────────────────────
 *
 * Ten rows, bounded by `MATCH_ROSTER_SIZE`; there is nothing to page. The
 * scoreboard is the whole body, so its panel fills the column and the table
 * scrolls inside it — a fixed cap showed eight of the ten under a head that
 * said 「共 10 名选手」, over 300px of blank column. The horizontal overflow of
 * ten columns still happens inside `DataTable`'s own scroller, so the shell
 * never grows a second scrollbar at the 1100px fold.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useMemo, useState } from 'react';

import { DataTable, Empty, type DataTableColumn, type SortState } from '../../../../design/data';
import { Button, cn } from '../../../../design/primitives';
import type { MatchViewModule, MatchViewProps } from '../viewContract';
import { openingEvidence } from './openingEvidence';
import { SelectedRoundLine, useAnalysisGate, ViewFrame, ViewPanel } from './viewChrome';
import {
  formatFixed,
  formatPercent,
  NO_VALUE,
  scoreboardRows,
  sortScoreboardRows,
  type ScoreboardRow,
} from './playersModel';
import {
  PlayerMatchDetail,
  PlayersInspector,
  type PlayerMatchDetailProps,
} from './playerMatchDetail';

export { PlayerMatchDetail, type PlayerMatchDetailProps };

/* ── the scoreboard ──────────────────────────────────────────────────────── */

export interface MatchScoreboardProps {
  readonly rows: readonly ScoreboardRow[];
  /** The player the Inspector is showing — `?player=`. */
  readonly activePlayerId: string | null;
  readonly onSelect: (playerId: string) => void;
  readonly sort: SortState | null;
  readonly onSortChange: (next: SortState | null) => void;
  /** Hides 首杀 / 首死 when the analysis carries no kill events at all. */
  readonly showOpeningDuels: boolean;
}

/**
 * The 单场记分板.
 *
 * Presentational and exported so the `markup` project can render it with real
 * rows — `renderToStaticMarkup` never lets a query resolve, so a table that
 * lived only inside the container could be asserted on in its loading state and
 * nowhere else.
 */
export function MatchScoreboard({
  rows,
  activePlayerId,
  onSelect,
  sort,
  onSortChange,
  showOpeningDuels,
}: MatchScoreboardProps) {
  const columns = useMemo(() => scoreboardColumns(showOpeningDuels), [showOpeningDuels]);

  return (
    <DataTable
      /* The scroll — both axes of it — happens in the table's own container,
         so a ten-column scoreboard never puts a second scrollbar on the shell
         (`base.css` sets `overflow: hidden` on `body`; it would simply clip).
         The container is the panel, which fills the column. */
      className="min-h-0 flex-1"
      caption={<Trans>这一场的记分板</Trans>}
      columns={columns}
      rows={rows}
      rowId={(row) => row.id}
      rowLabel={(row) => row.name}
      sort={sort}
      onSortChange={onSortChange}
      activeRowId={activePlayerId}
      onRowActivate={(rowId) => onSelect(rowId)}
    />
  );
}

function scoreboardColumns(showOpeningDuels: boolean): readonly DataTableColumn<ScoreboardRow>[] {
  const columns: DataTableColumn<ScoreboardRow>[] = [
    {
      id: 'name',
      header: <Trans>选手</Trans>,
      headerLabel: t`选手`,
      hideable: false,
      sortable: true,
      truncate: true,
      cell: (row) => <span className="truncate text-base">{row.name}</span>,
    },
    {
      id: 'team',
      header: <Trans>队伍</Trans>,
      headerLabel: t`队伍`,
      /* Not `truncate`: the name column already takes the table's slack, and a
         second clipping column was the one the browser starved — 「NAVI」 came
         out as 「N…」 in a 41px column beside 300px of blank 选手. A team name
         is short and is what tells two rows apart; it takes its own width.
         An unnamed team prints the dash rather than 「队伍 A」 — the context bar
         above already carries whatever name the demo record knows. */
      cell: (row) => (
        row.teamName === '' ? NO_VALUE : (
          <span
            data-player-team={row.team}
            className={cn(
              'inline-flex items-center gap-1.5 rounded-sm border px-1.5 py-0.5 text-xs font-medium',
              row.team === 'A'
                ? 'border-accent-300 bg-accent-100 text-accent-800'
                : 'border-warn-border bg-warn-surface text-warn-text',
            )}
          >
            <span
              aria-hidden="true"
              className={cn('size-1.5 flex-none rounded-full', row.team === 'A' ? 'bg-accent' : 'bg-team-b')}
            />
            {row.teamName}
          </span>
        )
      ),
    },
    {
      id: 'kills',
      header: <Trans>击杀</Trans>,
      headerLabel: t`击杀`,
      variant: 'numeric',
      sortable: true,
      cell: (row) => formatFixed(row.kills, 0),
    },
    {
      id: 'deaths',
      header: <Trans>死亡</Trans>,
      headerLabel: t`死亡`,
      variant: 'numeric',
      sortable: true,
      cell: (row) => formatFixed(row.deaths, 0),
    },
    {
      id: 'assists',
      header: <Trans>助攻</Trans>,
      headerLabel: t`助攻`,
      variant: 'numeric',
      sortable: true,
      cell: (row) => formatFixed(row.assists, 0),
    },
    {
      id: 'kd',
      header: <Trans>K/D</Trans>,
      headerLabel: t`K/D`,
      variant: 'numeric',
      sortable: true,
      cell: (row) => formatFixed(row.killDeathRatio, 2),
    },
    {
      id: 'adr',
      header: <Trans>ADR</Trans>,
      headerLabel: t`ADR`,
      variant: 'numeric',
      sortable: true,
      cell: (row) => formatFixed(row.adr, 1),
    },
    {
      id: 'headshot',
      header: <Trans>爆头率</Trans>,
      headerLabel: t`爆头率`,
      variant: 'numeric',
      sortable: true,
      cell: (row) => formatPercent(row.headshotRate),
    },
  ];

  /* 首杀 / 首死 are derived from the round event stream. Without one the
     columns would read 0 for everybody, which is a claim rather than a
     placeholder — so they are absent instead. §10.4's rule: 永远空的列和静默
     截断是同一个谎. */
  if (showOpeningDuels) {
    columns.push({
      id: 'opening',
      header: <Trans>首杀 / 首死</Trans>,
      headerLabel: t`首杀与首死`,
      variant: 'numeric',
      sortable: true,
      cell: (row) => `${formatFixed(row.openingKills, 0)} / ${formatFixed(row.openingDeaths, 0)}`,
    });
  }

  columns.push({
    id: 'highlights',
    header: <Trans>高光</Trans>,
    headerLabel: t`高光`,
    variant: 'numeric',
    sortable: true,
    cell: (row) => formatFixed(row.highlights, 0),
  });

  return columns;
}

/* ── the body ────────────────────────────────────────────────────────────── */

function PlayersBody({ demoId, context, updateContext }: MatchViewProps) {
  const gate = useAnalysisGate(demoId);
  const [sort, setSort] = useState<SortState | null>(null);

  const natural = useMemo(() => scoreboardRows(gate.analysis), [gate.analysis]);
  const rows = useMemo(() => sortScoreboardRows(natural, sort), [natural, sort]);
  const activePlayerId = context.player ?? rows[0]?.id ?? null;
  const opening = useMemo(() => openingEvidence(gate.analysis?.rounds ?? [], gate.analysis?.players ?? []), [gate.analysis]);
  const showOpeningDuels = opening.rounds > 0;
  const empty = gate.analysis !== undefined && rows.length === 0;

  return (
    <ViewFrame view="players" fill state={empty ? 'empty' : gate.state}>
      <ViewPanel
        id="scoreboard"
        title={<Trans>玩家</Trans>}
        fill
        {...(gate.analysis === undefined || empty
          ? {}
          : { hint: opening.unattributed > 0
            ? <Trans>{opening.unattributed} 个回合的首杀无法核实，首杀与首死总数暂不可用。</Trans>
            : <Trans>共 {rows.length} 名选手</Trans> })}
      >
        {gate.fallback ??
          (empty ? (
            <Empty
              className="m-3.5"
              headingLevel={3}
              title={<Trans>这份分析里没有选手</Trans>}
              description={
                <Trans>
                  没有选手数据，请重新分析比赛。
                </Trans>
              }
              actions={
                <Button variant="secondary" onClick={() => updateContext({ view: 'overview' })}>
                  <Trans>回到概览</Trans>
                </Button>
              }
            />
          ) : (
            <MatchScoreboard
              rows={rows}
              activePlayerId={activePlayerId}
              onSelect={(playerId) => updateContext({ player: playerId })}
              sort={sort}
              onSortChange={setSort}
              showOpeningDuels={showOpeningDuels}
            />
          ))}
      </ViewPanel>
      {/* The §4.4 selection, printed where the selection is — a deep link that
          arrives with a round has to say so inside the view too. */}
      <SelectedRoundLine round={context.round} />
    </ViewFrame>
  );
}

export const PlayersView: MatchViewModule = {
  id: 'players',
  inspectorMode: 'persistent',
  Body: PlayersBody,
  Inspector: PlayersInspector,
};
