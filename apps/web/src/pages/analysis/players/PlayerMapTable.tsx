/*
 * pages/players — 「按地图」 of 「玩家档案与趋势」.
 *
 * The artboard's columns are 地图 / 场次 / 胜率 / K/D / ADR. `PlayerMapItem`
 * carries `map_name` and a `PlayerAggregateStats`, which has matches, kills,
 * deaths, assists, headshots, damage, ADR and K/D — and **no wins**. 胜率 is
 * therefore not rendered: there is no numerator, and matches ÷ matches is not a
 * win rate. 爆头率 takes its place, because that one is derivable from fields
 * that are actually sent. Reported as a contract gap.
 *
 * `design/data/DataTable` rather than a hand-rolled `<table>`: it already owns
 * the 42px row, the 34px head, the sticky header and the scroll boundary, and
 * this table lives inside a column that has to keep its own scroll off `body`.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useMemo } from 'react';

import { DataTable, Empty, TableSkeleton, type DataTableColumn } from '../../../design/data';
import type { PlayerMapItem } from '../../../shared/desktop/dto';
import { mapDisplayName } from '../match/matchModel';
import { formatFixed, formatPercent, headshotRate, NO_VALUE } from './playerStats';

/*
 * A function, not a `const` table: `headerLabel` is copy — it is the column's
 * accessible name and its entry in 列配置 — so it goes through a `t` macro, and
 * a macro evaluated at module scope freezes whichever locale was active when
 * the module first loaded. Built per render, memoised by the caller.
 */
function mapColumns(): readonly DataTableColumn<PlayerMapItem>[] {
  return [
    {
      id: 'map',
      header: <Trans>地图</Trans>,
      headerLabel: t`地图`,
      truncate: true,
      minWidth: '140px',
      cell: (row) => mapDisplayName(row.map_name) ?? row.map_name ?? NO_VALUE,
    },
    {
      id: 'matches',
      header: <Trans>场次</Trans>,
      headerLabel: t`场次`,
      variant: 'numeric',
      cell: (row) => formatFixed(row.stats.matches, 0),
    },
    {
      id: 'kd',
      header: <Trans>K/D</Trans>,
      headerLabel: t`K/D`,
      variant: 'numeric',
      cell: (row) => formatFixed(row.stats.average_kill_death_ratio, 2),
    },
    {
      id: 'adr',
      header: <Trans>ADR</Trans>,
      headerLabel: t`ADR`,
      variant: 'numeric',
      cell: (row) => formatFixed(row.stats.average_adr, 1),
    },
    {
      id: 'headshots',
      header: <Trans>爆头率</Trans>,
      headerLabel: t`爆头率`,
      variant: 'numeric',
      cell: (row) => formatPercent(headshotRate(row.stats)),
    },
  ];
}

export interface PlayerMapTableProps {
  readonly rows: readonly PlayerMapItem[];
  readonly loading?: boolean | undefined;
  readonly activeMap?: string | undefined;
  readonly onSelectMap?: ((mapName: string) => void) | undefined;
}

export function PlayerMapTable({ rows, loading = false, activeMap, onSelectMap }: PlayerMapTableProps) {
  // Empty deps: the locale is fixed for the life of the process (a language
  // change is stored and applies at next launch), so the only thing this has
  // to avoid is being built before `boot.ts` activates it.
  const columns = useMemo(() => mapColumns(), []);

  return (
    <section className="flex min-h-48 flex-none flex-col overflow-hidden rounded-lg border border-divider bg-bg" data-player-maps="">
      <h2 className="flex h-[var(--h-panel-head)] flex-none items-center border-b border-divider bg-surface-chrome px-3 text-sm font-medium">
        <Trans>按地图</Trans>
      </h2>
      <DataTable
        caption={<Trans>按地图的成绩</Trans>}
        columns={columns}
        rows={rows}
        rowId={(row) => row.map_name ?? 'unknown'}
        activeRowId={activeMap === undefined || activeMap === '' ? null : activeMap}
        onRowActivate={onSelectMap === undefined ? undefined : (_id, row) => {
          if (row.map_name !== null && row.map_name !== '') onSelectMap(row.map_name);
        }}
        loading={loading}
        skeleton={<TableSkeleton rows={4} stage={t`正在读取地图统计`} className="m-4" />}
        empty={
          <Empty
            className="m-4"
            title={<Trans>还没有按地图的数据</Trans>}
            description={<Trans>分析这名选手的比赛之后，每张地图的场次与命中会在这里累积。</Trans>}
            actions={null}
          />
        }
      />
    </section>
  );
}
