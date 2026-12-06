/*
 * pages/players — the 「比较」 panel of 「06 玩家目录」.
 *
 * Two player identities, then one bar pair per available metric with both
 * numbers written out. Each bar has its own lane and shares the larger value
 * as its scale, so the comparison never reads as parts of one total.
 *
 * The page resolves the selected IDs through the existing player-profile query.
 * This panel remains a presentation of those reads, including partial failures,
 * so paging and searching the directory cannot change who is being compared.
 *
 * The bars are widths, not a chart: `style={{ width: '71%' }}` rather than a
 * Tailwind arbitrary value, because the number is data. Both bars are scaled
 * against the larger of the two so the comparison is between them and not
 * against an invented ceiling; the numbers above them are the actual values, so
 * the bar can never be the only place a reader gets the fact.
 *
 * ── One place per action ───────────────────────────────────────────────────
 *
 * Each card carries its own 「打开档案」, so both players have an entry and the
 * panel never has to pick one of them for a footer link. 「清空选择」 is drawn
 * here only when the caller hands over `onClear` — the folded drawer, where
 * this panel is the only action surface. Docked, the page's `SelectionBar`
 * already owns that button under the table, and the same action drawn twice
 * on one screen reads as two different actions.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { X } from 'lucide-react';
import type { ReactNode } from 'react';
import { Link } from 'react-router-dom';

import { Empty, Skeleton } from '../../../design/data';
import { Alert } from '../../../design/feedback';
import { Inspector } from '../../../design/layout';
import { Button } from '../../../design/primitives';
import type { PlayerDirectoryItem } from '../../../shared/desktop/dto';
import { RouteLink } from '../../shared/navigation/RouteLink';
import { formatFixed, formatPercent, headshotRate, NO_VALUE } from './playerStats';

/* ── one metric row ──────────────────────────────────────────────────────── */

interface MetricRow {
  readonly id: string;
  readonly label: ReactNode;
  /** `null` when the player has no value for it. */
  readonly left: number | null;
  readonly right: number | null;
  readonly print: (value: number | null) => string;
}

function metricRows(left: PlayerDirectoryItem, right: PlayerDirectoryItem): readonly MetricRow[] {
  return [
    {
      id: 'kd',
      label: <Trans>K/D</Trans>,
      left: left.stats.average_kill_death_ratio,
      right: right.stats.average_kill_death_ratio,
      print: (value) => formatFixed(value, 2),
    },
    {
      id: 'adr',
      label: <Trans>ADR</Trans>,
      left: left.stats.average_adr,
      right: right.stats.average_adr,
      print: (value) => formatFixed(value, 1),
    },
    {
      id: 'headshot',
      label: <Trans>爆头率</Trans>,
      left: headshotRate(left.stats),
      right: headshotRate(right.stats),
      print: formatPercent,
    },
    {
      id: 'matches',
      label: <Trans>比赛数</Trans>,
      left: left.stats.matches,
      right: right.stats.matches,
      print: (value) => formatFixed(value, 0),
    },
  ];
}

/** Both bars against the larger value, so 100% means "the better of these
 *  two" and never "the maximum imaginable". `0` when neither was measured. */
function barPercent(value: number | null, other: number | null): number {
  if (value === null || !Number.isFinite(value) || value <= 0) return 0;
  const ceiling = Math.max(value, other ?? 0);
  if (ceiling <= 0) return 0;
  return Math.round((value / ceiling) * 100);
}

function PlayerCard({
  player,
  emphasis,
  onRemove,
}: {
  readonly player: PlayerDirectoryItem;
  readonly emphasis: boolean;
  readonly onRemove?: ((steamId: string) => void) | undefined;
}) {
  return (
    <div
      data-compare-card={player.steam_id}
      className={`flex min-w-0 flex-1 flex-col gap-1 border-b-2 pb-3 ${emphasis ? 'border-accent' : 'border-neutral-400'}`}
    >
      <div className="flex items-start justify-between gap-1">
        <div className="min-w-0 truncate font-heading text-lg">{player.name}</div>
        {onRemove === undefined ? null : (
          <Button
            size="sm"
            variant="ghost"
            aria-label={t`将 ${player.name} 移出比较`}
            onClick={() => onRemove(player.steam_id)}
          >
            <X size={12} strokeWidth={1.5} aria-hidden="true" />
          </Button>
        )}
      </div>
      <div className="truncate text-xs text-neutral-600">
        {player.last_team ?? NO_VALUE}
        {' · '}
        <Trans>{player.stats.matches} 场</Trans>
      </div>
      <RouteLink
        to={`/players/${encodeURIComponent(player.steam_id)}`}
        className="text-xs"
        aria-label={t`打开 ${player.name} 的档案`}
      >
        <Trans>打开档案</Trans>
      </RouteLink>
    </div>
  );
}

/** The folded drawer's only way to clear; docked, `SelectionBar` has it. */
function ClearFooter({ onClear }: { readonly onClear: () => void }) {
  return (
    <Button variant="secondary" size="md" block onClick={onClear}>
      <Trans>清空选择</Trans>
    </Button>
  );
}

/* ── the panel ───────────────────────────────────────────────────────────── */

export interface PlayerComparePanelProps {
  /** In the order the boxes were ticked; 0, 1 or 2 entries. */
  readonly players: readonly PlayerDirectoryItem[];
  readonly pendingPlayers?: readonly {
    readonly id: string;
    readonly error: string | null;
    readonly onRetry: () => void;
  }[] | undefined;
  /** The active table row. It gives the persistent panel useful context
   * without silently adding that player to the compare selection. */
  readonly focusedPlayer?: PlayerDirectoryItem | undefined;
  /** The directory owns the URL selection; this is the focused row's shortcut. */
  readonly onComparePlayer?: ((steamId: string) => void) | undefined;
  /** Removes a single player from comparison without clearing the other. */
  readonly onRemovePlayer?: ((steamId: string) => void) | undefined;
  /** Replaces the second compared player when a third row is focused. */
  readonly onReplaceSecond?: ((steamId: string) => void) | undefined;
  /** How many may be compared, for the 「还差一名」 copy. */
  readonly limit: number;
  /**
   * Clears the selection. Pass it only where this panel is the sole action
   * surface (the folded drawer); the docked page draws the same button on its
   * `SelectionBar` and must not get a second one here.
   */
  readonly onClear?: (() => void) | undefined;
}

const NO_PENDING_PLAYERS: NonNullable<PlayerComparePanelProps['pendingPlayers']> = [];

export function PlayerComparePanel({
  players,
  pendingPlayers = NO_PENDING_PLAYERS,
  focusedPlayer,
  onComparePlayer,
  onRemovePlayer,
  onReplaceSecond,
  limit,
  onClear,
}: PlayerComparePanelProps) {
  const [left, right] = players;
  const candidate = focusedPlayer !== undefined && !players.some((player) => player.steam_id === focusedPlayer.steam_id)
    ? focusedPlayer
    : undefined;

  const compareAction = (size: 'sm' | 'lg', variant: 'primary' | 'secondary' = 'primary') => candidate === undefined || onComparePlayer === undefined ? undefined : (
    <Button
      size={size}
      variant={variant}
      block={size === 'lg'}
      aria-label={left === undefined ? undefined : t`与 ${candidate.name} 比较`}
      title={candidate.name}
      onClick={() => onComparePlayer(candidate.steam_id)}
    >
      {left === undefined ? (
        <Trans>加入比较</Trans>
      ) : (
        <span className="min-w-0 truncate">
          <Trans>把 {candidate.name} 加入比较</Trans>
        </span>
      )}
    </Button>
  );

  if (pendingPlayers.length > 0) {
    const selectedCount = players.length + pendingPlayers.length;
    const failed = pendingPlayers.some((player) => player.error !== null);
    return (
      <Inspector
        title={<Trans>比较</Trans>}
        label={t`比较`}
        summary={failed
          ? <Trans>已选 {selectedCount} 名 · 部分档案未能读取</Trans>
          : <Trans>已选 {selectedCount} 名 · 正在读取档案</Trans>}
        summaryActions={onClear === undefined ? undefined : <Button size="sm" onClick={onClear}><Trans>清空选择</Trans></Button>}
        footer={onClear === undefined ? undefined : <ClearFooter onClear={onClear} />}
      >
        {players.length === 0 ? null : (
          <div className="flex flex-col gap-3">
            {players.map((player) => <PlayerCard key={player.steam_id} player={player} emphasis={false} onRemove={onRemovePlayer} />)}
          </div>
        )}
        {pendingPlayers.map((player) => (
          <div key={player.id} data-compare-pending={player.id}>
            {player.error === null ? (
              <div role="status" aria-busy="true" className="flex flex-col gap-2">
                <Skeleton className="h-16" />
                <p className="break-words text-base leading-normal text-neutral-600"><Trans>正在读取 {player.id} 的档案</Trans></p>
              </div>
            ) : (
              <Alert
                variant="danger"
                action={{ label: <Trans>重试</Trans>, onAction: player.onRetry }}
                detail={player.error}
              >
                <Trans>选手 {player.id} 的档案未能读取</Trans>
              </Alert>
            )}
          </div>
        ))}
      </Inspector>
    );
  }

  if (left === undefined) {
    if (focusedPlayer !== undefined) {
      const metrics = [
        { id: 'matches', label: <Trans>比赛</Trans>, value: formatFixed(focusedPlayer.stats.matches, 0) },
        { id: 'kd', label: <Trans>K/D</Trans>, value: formatFixed(focusedPlayer.stats.average_kill_death_ratio, 2) },
        { id: 'adr', label: <Trans>ADR</Trans>, value: formatFixed(focusedPlayer.stats.average_adr, 1) },
        { id: 'headshots', label: <Trans>爆头率</Trans>, value: formatPercent(headshotRate(focusedPlayer.stats)) },
        { id: 'kills', label: <Trans>击杀</Trans>, value: formatFixed(focusedPlayer.stats.kills, 0) },
        { id: 'deaths', label: <Trans>死亡</Trans>, value: formatFixed(focusedPlayer.stats.deaths, 0) },
      ];
      return (
        <Inspector
          title={<Trans>选手档案</Trans>}
          label={t`选手档案`}
          summary={<Trans>当前查看 {focusedPlayer.name}</Trans>}
          summaryActions={
            <Button asChild size="sm" variant="primary">
              <Link to={`/players/${encodeURIComponent(focusedPlayer.steam_id)}`}>
                <Trans>打开档案</Trans>
              </Link>
            </Button>
          }
          footer={
            <>
              <Button asChild variant="primary" size="lg" block>
                <Link to={`/players/${encodeURIComponent(focusedPlayer.steam_id)}`}>
                  <Trans>打开 {focusedPlayer.name} 的档案</Trans>
                </Link>
              </Button>
              {compareAction('lg', 'secondary')}
            </>
          }
        >
          <section data-focused-player={focusedPlayer.steam_id}>
            <header className="pb-3">
              <h3 className="break-words font-heading text-xl">{focusedPlayer.name}</h3>
              {focusedPlayer.last_team === null ? null : <p className="text-sm leading-normal text-neutral-600">{focusedPlayer.last_team}</p>}
            </header>
            <dl className="border-t border-divider py-3 text-sm">
              {metrics.map((metric) => (
                <div key={metric.id} className="flex min-h-7 items-center justify-between gap-3">
                  <dt className="text-neutral-600">{metric.label}</dt>
                  <dd className="font-mono text-xs tabular-nums">{metric.value}</dd>
                </div>
              ))}
            </dl>
          </section>
        </Inspector>
      );
    }
    return (
      <Inspector title={<Trans>比较</Trans>} label={t`比较`}>
        <Empty
          title={<Trans>还没有选中选手</Trans>}
          description={
            <Trans>勾选最多 {limit} 名选手，比较 K/D、ADR 和爆头率。</Trans>
          }
          actions={null}
        />
      </Inspector>
    );
  }

  if (right === undefined) {
    const addToCompare = compareAction('lg');
    return (
      <Inspector
        title={<Trans>比较</Trans>}
        label={t`比较`}
        summary={<Trans>已选 {left.name}，还差一名</Trans>}
        summaryActions={
          <>
            {compareAction('sm')}
            {onClear === undefined ? null : (
              <Button variant="secondary" size="sm" onClick={onClear}>
                <Trans>清空选择</Trans>
              </Button>
            )}
          </>
        }
        footer={addToCompare === undefined && onClear === undefined ? undefined : (
          <>{addToCompare}{onClear === undefined ? null : <ClearFooter onClear={onClear} />}</>
        )}
      >
        <div className="flex gap-3">
          <PlayerCard player={left} emphasis onRemove={onRemovePlayer} />
        </div>
        <p className="text-base leading-normal text-neutral-700">
          <Trans>再选择一名选手进行比较。</Trans>
        </p>
      </Inspector>
    );
  }

  const rows = metricRows(left, right);

  const swapFooter = candidate === undefined || onReplaceSecond === undefined ? null : (
    <div data-compare-third={candidate.steam_id} className="flex flex-col gap-2 border-t border-divider pt-3">
      <div className="flex items-center justify-between gap-2 text-xs text-neutral-600">
        <span className="min-w-0 truncate">
          <Trans>当前聚焦：{candidate.name}</Trans>
        </span>
        <RouteLink to={`/players/${encodeURIComponent(candidate.steam_id)}`} className="flex-none text-xs">
          <Trans>打开档案</Trans>
        </RouteLink>
      </div>
      <Button
        variant="secondary"
        size="sm"
        block
        onClick={() => onReplaceSecond(candidate.steam_id)}
      >
        <Trans>用 {candidate.name} 替换 {right.name}</Trans>
      </Button>
    </div>
  );

  return (
    <Inspector
      title={<Trans>比较</Trans>}
      label={t`比较`}
      summary={
        <Trans>
          比较 {left.name} 与 {right.name}
        </Trans>
      }
      summaryActions={
        onClear === undefined ? undefined : (
          <Button variant="secondary" size="sm" onClick={onClear}>
            <Trans>清空选择</Trans>
          </Button>
        )
      }
      footer={onClear === undefined && swapFooter === null ? undefined : (
        <>
          {swapFooter}
          {onClear === undefined ? null : <ClearFooter onClear={onClear} />}
        </>
      )}
    >
      <div className="flex gap-3">
        <PlayerCard player={left} emphasis onRemove={onRemovePlayer} />
        <PlayerCard player={right} emphasis={false} onRemove={onRemovePlayer} />
      </div>

      <div className="flex flex-col gap-3">
        {rows.map((row) => (
          <div key={row.id} data-compare-metric={row.id}>
            <div className="mb-1 flex justify-between text-xs text-neutral-600">
              <span>{row.label}</span>
              <span className="font-mono tabular-nums">
                {row.print(row.left)} · {row.print(row.right)}
              </span>
            </div>
            <div className="flex flex-col gap-1">
              <div
                className="h-1.5 rounded-full bg-accent"
                style={{ width: `${String(barPercent(row.left, row.right))}%` }}
                aria-hidden="true"
              />
              <div
                className="h-1.5 rounded-full bg-neutral-400"
                style={{ width: `${String(barPercent(row.right, row.left))}%` }}
                aria-hidden="true"
              />
            </div>
          </div>
        ))}
      </div>
    </Inspector>
  );
}
