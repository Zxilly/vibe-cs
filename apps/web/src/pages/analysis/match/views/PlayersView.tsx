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
import { useMemo, useState, type ReactNode } from 'react';

import { useMatchAnalysis } from '../../../../data/match';
import { DataTable, Empty, type DataTableColumn, type SortState } from '../../../../design/data';
import { Button, cn } from '../../../../design/primitives';
import { HighlightRow, formatWeaponName, type HighlightCandidate } from '../../../../domain/match';
import type { AnalysisWorkspace, Highlight } from '../../../../shared/desktop/viewModels';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchVideoAction, MatchViewModule, MatchViewProps } from '../viewContract';
import { rosterIndex } from './duelsModel';
import { openingEvidence } from './openingEvidence';
import { highlightSelection } from './highlightModel';
import { SelectedRoundLine, useAnalysisGate, ViewFrame, ViewPanel } from './viewChrome';
import {
  formatFixed,
  formatPercent,
  highlightKindOf,
  NO_VALUE,
  playerHighlights,
  scoreboardRows,
  sortScoreboardRows,
  weaponBreakdown,
  type ScoreboardRow,
} from './playersModel';

/* ── pieces ──────────────────────────────────────────────────────────────── */

/**
 * A sub-panel head. The artboard draws it at 32px; `--h-thead` (34) is the
 * §3.4 token for a header strip above rows and is the 2px fold that table
 * already signed off on, so no bare 32 is written down.
 */
function PanelHead({ children }: { readonly children: ReactNode }) {
  return (
    <div className="flex h-[var(--h-thead)] items-center border-b border-divider px-2.5 font-heading text-xs tracking-widest text-neutral-700">
      {children}
    </div>
  );
}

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

/* ── the Inspector ───────────────────────────────────────────────────────── */

/** 「AK-47 16 杀」 — the artboard's four rows, with the tail folded into 其他. */
const WEAPON_LIMIT = 4;

export interface PlayerMatchDetailProps {
  readonly analysis: AnalysisWorkspace;
  readonly row: ScoreboardRow;
  /** The workspace action, for every highlight row's own 「加入作品」. */
  readonly addToVideo: MatchVideoAction;
}

/**
 * 「按选手浏览这一场」 — the tiles, the weapon breakdown and the highlights.
 *
 * Exported for the same reason `MatchScoreboard` is: it is the only way a
 * markup test gets to see it with real numbers.
 */
export function PlayerMatchDetail({ analysis, row, addToVideo }: PlayerMatchDetailProps) {
  const weapons = weaponBreakdown(analysis.rounds, row.id, WEAPON_LIMIT);
  const highlights = playerHighlights(analysis, row.id);
  const opening = openingEvidence(analysis.rounds, analysis.players);

  return (
    <div data-player-detail={row.id} className="flex flex-col gap-3.5">
      {/* The tiles wrap rather than split the width evenly: 「16 / 19 / 4」 is
          wider than 「68.8」, and an even third of a 380px panel folded it onto
          two lines. Each tile takes its content and a share of the rest. */}
      <div className="flex flex-none flex-wrap overflow-hidden rounded-md border border-divider">
        <StatCell label={<Trans>K / D / A</Trans>}>
          {`${formatFixed(row.kills, 0)} / ${formatFixed(row.deaths, 0)} / ${formatFixed(row.assists, 0)}`}
        </StatCell>
        <StatCell label={<Trans>ADR</Trans>}>{formatFixed(row.adr, 1)}</StatCell>
        <StatCell label={<Trans>爆头率</Trans>} last={opening.rounds === 0}>
          {formatPercent(row.headshotRate)}
        </StatCell>
        {/* 首杀 / 首死 only when the round event stream exists — see the table. */}
        {opening.rounds === 0 ? null : (
          <StatCell label={<Trans>首杀 / 首死</Trans>} last>
            {`${formatFixed(row.openingKills, 0)} / ${formatFixed(row.openingDeaths, 0)}`}
          </StatCell>
        )}
      </div>
      {opening.unattributed > 0 && (
        <p className="text-base leading-normal text-neutral-700">
          <Trans>{opening.unattributed} 个回合的首杀无法核实，首杀与首死总数暂不可用。</Trans>
        </p>
      )}

      <section data-player-weapons="" className="flex-none overflow-hidden rounded-md border border-divider">
        <PanelHead>
          <Trans>武器</Trans>
        </PanelHead>
        {weapons === null ? (
          /* Not an empty list: 「这份分析没有事件流」 is a different sentence from
             「他没有击杀」, and only the first one is true here. The artboard's
             「命中 34%」 is missing for good (`data/match.ts` gap 3) — there is no
             weapon-fire event, so a hit rate has no denominator. */
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>这份分析没有逐条击杀事件，武器分布无法统计。</Trans>
          </p>
        ) : weapons.total === 0 ? (
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>这一场没有记到他的击杀。</Trans>
          </p>
        ) : (
          <ul className="flex list-none flex-col gap-2.5 p-2.5 text-sm">
            {weapons.entries.map((entry) => (
              <WeaponBar
                key={entry.weapon}
                name={formatWeaponName(entry.weapon)}
                kills={entry.kills}
                total={weapons.total}
              />
            ))}
            {weapons.other === 0 ? null : (
              <WeaponBar name={<Trans>其他</Trans>} kills={weapons.other} total={weapons.total} />
            )}
          </ul>
        )}
      </section>

      <section data-player-highlights="" className="flex-none overflow-hidden rounded-md border border-divider">
        <PanelHead>
          <Trans>这一场的高光</Trans>
        </PanelHead>
        {highlights.length === 0 ? (
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>检测器没有在这一场里给他标出高光。</Trans>
          </p>
        ) : (
          <ul className="list-none">
            {highlights.map((highlight) => {
              const candidate = toCandidate(highlight, row.name, analysis.tick_rate);
              return (
                <li key={highlight.id}>
                  <HighlightRow
                    highlight={candidate}
                    density="compact"
                    action={
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={addToVideo.disabled}
                        {...(addToVideo.disabledReason === undefined
                          ? {}
                          : { disabledReason: addToVideo.disabledReason })}
                        onClick={() => addToVideo.onAdd?.(highlightSelection(candidate))}
                      >
                        <Trans>加入作品</Trans>
                      </Button>
                    }
                  />
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </div>
  );
}

function toCandidate(highlight: Highlight, subject: string, tickRate: number): HighlightCandidate {
  return {
    id: highlight.id,
    kind: highlightKindOf(highlight.kind),
    playerId: highlight.player_id,
    tickRate,
    /* The detector's own phrasing wins over the kind table's generic word —
       「1v3 残局」 says more than 「残局」 — and falls back to it when absent. */
    ...(highlight.label.trim() === '' ? {} : { label: highlight.label }),
    round: highlight.round,
    subject,
    ...(highlight.description.trim() === '' ? {} : { description: highlight.description }),
    startTick: highlight.start_tick,
    endTick: highlight.end_tick,
  };
}

function StatCell({
  label,
  last = false,
  children,
}: {
  readonly label: ReactNode;
  readonly last?: boolean | undefined;
  readonly children: ReactNode;
}) {
  return (
    <div className={last ? 'flex-auto px-3 py-2.5' : 'flex-auto border-r border-divider px-3 py-2.5'}>
      <div className="text-xs text-neutral-600">{label}</div>
      <div className="whitespace-nowrap font-mono text-lg tabular-nums">{children}</div>
    </div>
  );
}

function WeaponBar({
  name,
  kills,
  total,
}: {
  readonly name: ReactNode;
  readonly kills: number;
  readonly total: number;
}) {
  /* The bar is redundant with the number beside it — a shape for comparing rows
     at a glance, never the only carrier of the value (§6.2). The width is a
     computed percentage, so it is an inline style rather than a Tailwind
     arbitrary value; no colour or size is written down here. */
  const share = total <= 0 ? 0 : Math.round((kills / total) * 100);
  return (
    <li>
      <div className="mb-1 flex items-baseline justify-between gap-2">
        <span className="min-w-0 truncate">{name}</span>
        <span className="flex-none font-mono text-xs tabular-nums">
          <Trans>{kills} 杀</Trans>
        </span>
      </div>
      <div aria-hidden="true" className="h-2 overflow-hidden rounded-full bg-neutral-200">
        <div className="h-2 rounded-full bg-accent" style={{ width: `${String(share)}%` }} />
      </div>
    </li>
  );
}

function PlayersInspector({
  demoId,
  context,
  updateContext,
  addToVideo,
  collapsed,
}: MatchViewProps) {
  const analysis = useMatchAnalysis(demoId === '' ? null : demoId);

  const rows = useMemo(() => scoreboardRows(analysis.data), [analysis.data]);
  const index = useMemo(() => rosterIndex(analysis.data), [analysis.data]);
  const effectivePlayerId = context.player ?? rows[0]?.id ?? null;
  const row = effectivePlayerId === null
    ? undefined
    : rows.find((entry) => entry.id === effectivePlayerId);

  if (row === undefined || analysis.data === undefined) {
    /* A selected id the analysis does not know still gets a name — the raw id.
       An Inspector that goes mute while a selection is in effect hides the
       selection rather than explaining it. */
    const fallbackName =
      context.player === null ? '' : (index.get(context.player)?.name ?? context.player);
    return (
      <MatchInspectorPanel
        title={context.player === null ? <Trans>选中项</Trans> : <Trans>选中：{fallbackName}</Trans>}
        summary={context.player === null ? <Trans>未选中任何选手</Trans> : fallbackName}
        addToVideo={addToVideo}
        collapsed={collapsed}
      >
        <p className="text-base leading-normal text-neutral-700">
          {context.player === null ? (
            <Trans>选择选手查看本场表现。</Trans>
          ) : (
            <Trans>这场比赛没有该选手，请重新选择。</Trans>
          )}
        </p>
      </MatchInspectorPanel>
    );
  }

  const highlights = playerHighlights(analysis.data, row.id).map((highlight) =>
    highlightSelection(toCandidate(highlight, row.name, analysis.data.tick_rate)),
  );
  const playerAddToVideo = highlights.length === 0 && !addToVideo.disabled
    ? {
        ...addToVideo,
        disabled: true,
        disabledReason: t`这名选手没有检出高光，请到 2D 回放中选段后再加入作品`,
      }
    : addToVideo;

  return (
    <MatchInspectorPanel
      title={<Trans>选中：{row.name}</Trans>}
      summary={`${row.name} · ${formatFixed(row.kills, 0)} / ${formatFixed(row.deaths, 0)} / ${formatFixed(row.assists, 0)}`}
      addToVideo={playerAddToVideo}
      addLabel={highlights.length > 0
        ? <Trans>把这名选手的 {highlights.length} 条高光加入作品</Trans>
        : <Trans>把这名选手加入作品</Trans>}
      batch={highlights.length > 0 ? highlights : undefined}
      collapsed={collapsed}
      /* The artboard's two seconds. Both are navigations inside the workspace,
         so the focused player travels with them — §4.4: changing the view
         clears nothing. */
      secondaryActions={
        <>
          <Button variant="secondary" size="sm" grow onClick={() => updateContext({ view: 'replay', player: row.id })}>
            <Trans>2D 回放</Trans>
          </Button>
          <Button variant="secondary" size="sm" grow onClick={() => updateContext({ view: 'duels', player: row.id })}>
            <Trans>查看对位</Trans>
          </Button>
        </>
      }
    >
      <PlayerMatchDetail analysis={analysis.data} row={row} addToVideo={addToVideo} />
    </MatchInspectorPanel>
  );
}

export const PlayersView: MatchViewModule = {
  id: 'players',
  inspectorMode: 'persistent',
  Body: PlayersBody,
  Inspector: PlayersInspector,
};
