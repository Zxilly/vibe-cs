import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { DataTable, type DataTableColumn } from '../../../../design/data';
import { Alert } from '../../../../design/feedback';
import { ROUND_END_REASON, ROUND_END_REASONS } from '../../../../domain/match';
import type { AnalysisWorkspace } from '../../../../shared/desktop/viewModels';
import type { MatchContextPatch } from '../workspaceContext';
import { economyAvailability, economyTotals, sideEconomyRows, type SideEconomyRow } from './economyModel';
import { winsByReason } from './matchAggregates';
import { formatMoney, formatReason } from './playersModel';
import { ViewPanel } from './viewChrome';

/* ── the economy table ───────────────────────────────────────────────────── */

export interface EconomyPanelProps {
  readonly analysis: AnalysisWorkspace;
  readonly teamAName: ReactNode;
  readonly teamBName: ReactNode;
  readonly selectedRound: number | null;
  readonly onUpdateContext: (patch: MatchContextPatch) => void;
}

export function EconomyPanel({
  analysis,
  teamAName,
  teamBName,
  selectedRound,
  onUpdateContext,
}: EconomyPanelProps) {
  const { i18n } = useLingui();
  const availability = economyAvailability(analysis.insights);
  const rows = sideEconomyRows(analysis);
  const totals = economyTotals(rows);

  const columns: readonly DataTableColumn<SideEconomyRow>[] = [
    {
      id: 'round',
      header: <Trans>回合</Trans>,
      variant: 'numeric',
      width: '4.5rem',
      hideable: false,
      cell: (row) => row.round,
    },
    {
      id: 'winner',
      header: <Trans>胜方</Trans>,
      truncate: true,
      cell: (row) => (
        <span className="flex min-w-0 items-center gap-2">
          <span className="min-w-0 truncate">{row.winner === 'a' ? teamAName : teamBName}</span>
          <span className="flex-none text-xs text-neutral-600">
            {i18n._(ROUND_END_REASON[row.reason].label)}
          </span>
        </span>
      ),
    },
    {
      id: 'ct-purchases',
      header: <Trans>CT 购买</Trans>,
      variant: 'numeric',
      width: '6rem',
      cell: (row) => row.ct.purchases,
    },
    {
      id: 'ct-spend',
      header: <Trans>CT 花费</Trans>,
      variant: 'numeric',
      width: '7rem',
      cell: (row) => formatMoney(row.ct.spend),
    },
    {
      id: 't-purchases',
      header: <Trans>T 购买</Trans>,
      variant: 'numeric',
      width: '6rem',
      cell: (row) => row.t.purchases,
    },
    {
      id: 't-spend',
      header: <Trans>T 花费</Trans>,
      variant: 'numeric',
      width: '7rem',
      cell: (row) => formatMoney(row.t.spend),
    },
  ];

  return (
    <ViewPanel
      id="economy"
      title={<Trans>经济</Trans>}
      /* Stated in the head, not in a footnote: a reader who takes 「CT 购买」 for
         「主队购买」 would read the second half of the match backwards. */
    >
      {!availability.present ? (
        <p className="px-3.5 py-3 text-base leading-normal text-neutral-700">
          <Trans>这份分析结果里没有洞察数据，经济统计无法显示。</Trans>
        </p>
      ) : !availability.available ? (
        <div className="p-3.5">
          <Alert
            variant="info"
            action={{
              label: <Trans>看回合详情</Trans>,
              onAction: () => onUpdateContext({ view: 'rounds' }),
            }}
          >
            {/* The service's own sentence, not a rewrite of it: it knows why the
                pass could not run and this page does not. */}
            <Trans>这批 Demo 没有可用的购买事件{formatReason(availability.reason)}</Trans>
          </Alert>
        </div>
      ) : (
        <>
          <DataTable
            caption={<Trans>每回合按阵营统计的购买事件</Trans>}
            columns={columns}
            rows={rows}
            rowId={(row) => String(row.round)}
            activeRowId={selectedRound === null ? null : String(selectedRound)}
            onRowActivate={(_id, row) => onUpdateContext({ view: 'rounds', round: row.round })}
            className="max-h-96"
          />
          <p
            data-match-economy-total=""
            className="flex flex-wrap items-center gap-x-5 gap-y-1 border-t border-divider px-3.5 py-2 text-sm leading-normal text-neutral-700"
          >
            <span>
              <Trans>共 {totals.rounds} 回合</Trans>
            </span>
            <span className="font-mono tabular-nums">
              <Trans>
                CT {totals.ct.purchases} 次 · {formatMoney(totals.ct.spend)}
              </Trans>
            </span>
            <span className="font-mono tabular-nums">
              <Trans>
                T {totals.t.purchases} 次 · {formatMoney(totals.t.spend)}
              </Trans>
            </span>
            {totals.unattributed > 0 ? (
              <span data-match-economy-unattributed="" className="text-warn-text">
                <Trans>{totals.unattributed} 次购买没能归属到阵营</Trans>
              </span>
            ) : null}
            {totals.ct.spend === null || totals.t.spend === null ? (
              <span className="text-neutral-600">
                <Trans>部分回合缺少价格，花费合计显示为「—」</Trans>
              </span>
            ) : null}
          </p>
        </>
      )}
    </ViewPanel>
  );
}

/* ── how the rounds ended ────────────────────────────────────────────────── */

export interface RoundOutcomePanelProps {
  readonly analysis: AnalysisWorkspace;
  readonly teamAName: ReactNode;
  readonly teamBName: ReactNode;
}

export function RoundOutcomePanel({ analysis, teamAName, teamBName }: RoundOutcomePanelProps) {
  const { i18n } = useLingui();
  const wins = winsByReason(analysis.rounds);
  const rows = ROUND_END_REASONS.map((reason) => ({
    reason,
    a: wins.a[reason],
    b: wins.b[reason],
  })).filter((row) => row.a > 0 || row.b > 0);

  const totalA = ROUND_END_REASONS.reduce((sum, reason) => sum + wins.a[reason], 0);
  const totalB = ROUND_END_REASONS.reduce((sum, reason) => sum + wins.b[reason], 0);

  return (
    <ViewPanel
      id="round-outcomes"
      title={<Trans>回合结束方式</Trans>}
    >
      {rows.length === 0 ? (
        <p className="px-3.5 py-3 text-base leading-normal text-neutral-700">
          <Trans>这场比赛还没有解析出回合。</Trans>
        </p>
      ) : (
        <DataTable
          caption={<Trans>两支队伍分别以哪种方式赢下回合</Trans>}
          columns={[
            {
              id: 'reason',
              header: <Trans>结束原因</Trans>,
              hideable: false,
              cell: (row) => i18n._(ROUND_END_REASON[row.reason].label),
            },
            { id: 'a', header: teamAName, variant: 'numeric', cell: (row) => row.a },
            { id: 'b', header: teamBName, variant: 'numeric', cell: (row) => row.b },
          ]}
          rows={rows}
          rowId={(row) => row.reason}
        />
      )}
      <p className="border-t border-divider px-3.5 py-2 font-mono text-xs tabular-nums text-neutral-700">
        {`${totalA} - ${totalB}`}
      </p>
    </ViewPanel>
  );
}
