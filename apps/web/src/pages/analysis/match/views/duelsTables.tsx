import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useMemo } from 'react';

import { cn } from '../../../../design/cn';
import { DataTable, type DataTableColumn } from '../../../../design/data';
import { Badge, Button, MenuItem } from '../../../../design/primitives';
import { formatTickTimecode, formatWeaponName } from '../../../../domain/match';
import type { PlayerMatchupInsightRecord } from '../../../../shared/desktop/dto';
import type { MatchVideoAction } from '../viewContract';
import {
  cellWashPercent,
  type DuelMatrix,
  type DuelMatrixRow,
  type PairKill,
  type RosterEntry,
} from './duelsModel';
import type { OpeningDuel } from './openingEvidence';
import { formatFixed, NO_VALUE } from './playersModel';

/* ── the matrix ──────────────────────────────────────────────────────────── */

/**
 * A player's name, set alike on both axes: the matrix is the same ten people
 * read two ways, so a column head steps out of the header type (small, upper
 * case, mono for a numeric column), which would also lose the case a name
 * like 「m0NESY」 carries.
 */
const PLAYER_NAME_CLASS = 'font-body text-base font-normal normal-case tracking-normal text-text';

/** Every opponent column is as wide, so the grid reads as a grid. */
const OPPONENT_COLUMN_WIDTH = '112px';

export interface DuelMatrixTableProps {
  readonly matrix: DuelMatrix;
  /** 「Aurora ＼ Meridian」 — the corner cell of the artboard. */
  readonly rowTeamName: string;
  readonly columnTeamName: string;
  readonly activePlayerId: string | null;
  readonly activeOpponentId: string | null;
  readonly onSelectPlayer: (playerId: string) => void;
  readonly onSelectPair: (playerId: string, opponentId: string) => void;
}

/**
 * 对位矩阵. Presentational and exported so the `markup` project can render it
 * with resolved numbers.
 *
 * Every cell prints its count, so the accent wash on top of it is redundant by
 * construction — §6.2's 「不要用颜色单独承载含义」 holds in greyscale and for a
 * screen reader, which hears the full sentence off `aria-label`.
 */
export function DuelMatrixTable({
  matrix,
  rowTeamName,
  columnTeamName,
  activePlayerId,
  activeOpponentId,
  onSelectPlayer,
  onSelectPair,
}: DuelMatrixTableProps) {
  const columns = useMemo<readonly DataTableColumn<DuelMatrixRow>[]>(() => {
    const head: DataTableColumn<DuelMatrixRow> = {
      id: 'player',
      header:
        rowTeamName === '' || columnTeamName === '' ? (
          <Trans>行方 ＼ 列方</Trans>
        ) : (
          <>
            {rowTeamName} ＼ {columnTeamName}
          </>
        ),
      headerLabel: t`行方与列方`,
      hideable: false,
      truncate: true,
      cell: (row) => <span className={cn('truncate', PLAYER_NAME_CLASS)}>{row.player.name}</span>,
    };

    const cells = matrix.columns.map(
      (opponent): DataTableColumn<DuelMatrixRow> => ({
        id: opponent.id,
        header: <span className={cn('block text-center', PLAYER_NAME_CLASS)}>{opponent.name}</span>,
        headerLabel: opponent.name,
        width: OPPONENT_COLUMN_WIDTH,
        /* `TableCellAlign` is start / end only — the design layer has no centre
           because no artboard column is centred except this matrix, and the
           cell button spans the column anyway. */
        variant: 'numeric',
        cell: (row) => {
          const cell = row.cells.find((entry) => entry.opponent.id === opponent.id);
          if (cell === undefined) return NO_VALUE;
          return (
            <MatrixCell
              killerName={row.player.name}
              victimName={opponent.name}
              kills={cell.kills}
              maxKills={matrix.maxKills}
              selected={row.player.id === activePlayerId && opponent.id === activeOpponentId}
              onSelect={() => onSelectPair(row.player.id, opponent.id)}
            />
          );
        },
      }),
    );

    const total: DataTableColumn<DuelMatrixRow> = {
      id: 'total',
      header: <Trans>合计</Trans>,
      headerLabel: t`合计`,
      variant: 'numeric',
      hideable: false,
      cell: (row) => formatFixed(row.kills, 0),
    };

    return [head, ...cells, total];
  }, [matrix, rowTeamName, columnTeamName, activePlayerId, activeOpponentId, onSelectPair]);

  return (
    <DataTable
      /* The panel already draws the rule; the cap keeps both axes of the
         scroll inside the table's own container (§10.3). */
      className="max-h-96"
      caption={<Trans>对位矩阵：行方对列方的击杀数</Trans>}
      columns={columns}
      rows={matrix.rows}
      rowId={(row) => row.player.id}
      rowLabel={(row) => row.player.name}
      activeRowId={activePlayerId}
      onRowActivate={(rowId) => onSelectPlayer(rowId)}
    />
  );
}

function MatrixCell({
  killerName,
  victimName,
  kills,
  maxKills,
  selected,
  onSelect,
}: {
  readonly killerName: string;
  readonly victimName: string;
  readonly kills: number;
  readonly maxKills: number;
  readonly selected: boolean;
  readonly onSelect: () => void;
}) {
  /* A zero is a measurement here — both players were on the server all match —
     but there is no evidence list behind it, so it is text rather than a
     control that would open an empty panel. */
  if (kills <= 0) {
    return <span className="block px-2 py-1 text-center text-neutral-500">{formatFixed(kills, 0)}</span>;
  }

  const wash = cellWashPercent(kills, maxKills);
  return (
    <button
      type="button"
      data-duel-cell={`${killerName}>${victimName}`}
      aria-pressed={selected}
      aria-label={t`${killerName} 击杀 ${victimName} ${kills} 次`}
      onClick={onSelect}
      className={
        selected
          ? 'block w-full cursor-pointer px-2 py-1 outline-2 -outline-offset-2 outline-accent'
          : 'block w-full cursor-pointer px-2 py-1'
      }
      /* The wash is a computed share of the accent ramp, so it is an inline
         style rather than a utility; the colour itself is still a token. */
      style={{ backgroundColor: `color-mix(in srgb, var(--color-accent) ${String(wash)}%, transparent)` }}
    >
      {formatFixed(kills, 0)}
    </button>
  );
}

/* ── the opening duels ───────────────────────────────────────────────────── */

export interface OpeningDuelTableProps {
  readonly duels: readonly OpeningDuel[];
  readonly index: ReadonlyMap<string, RosterEntry>;
  readonly tickRate: number;
  readonly activeRound: number | null;
  readonly onSelectRound: (duel: OpeningDuel) => void;
  readonly onLocate: (duel: OpeningDuel) => void;
  readonly addToVideo?: MatchVideoAction | undefined;
  readonly onAddDuel?: ((duel: OpeningDuel) => void) | undefined;
}

/** 首杀对决 — one row per round that had an attributed first kill. */
export function OpeningDuelTable({
  duels,
  index,
  tickRate,
  activeRound,
  onSelectRound,
  onLocate,
  addToVideo,
  onAddDuel,
}: OpeningDuelTableProps) {
  const columns = useMemo<readonly DataTableColumn<OpeningDuel>[]>(
    () => [
      {
        id: 'round',
        header: <Trans>回合</Trans>,
        headerLabel: t`回合`,
        variant: 'numeric',
        hideable: false,
        width: '72px',
        cell: (duel) => formatFixed(duel.round, 0),
      },
      /*
       * These two columns name *people*, not facts, so they carry
       * `context: 'duel-column'`: bare 首杀 is `domain/match`'s highlight kind
       * (Opening kill), and a column of player names headed "Opening kill"
       * reads as the wrong part of speech — it wants "Opening killer". 被击杀
       * is tagged with it as the other half of the pair rather than left bare,
       * so the two headers are translated as one thought.
       *
       * 回合 / 武器 / 时间码 below stay untagged on purpose. They are the same
       * word with the same meaning as everywhere else in the app, and forking
       * them would produce two catalogue entries free to drift — 穿墙 and 爆头
       * are each shared by eight call sites today and are the better model.
       */
      {
        id: 'killer',
        header: <Trans context="duel-column">首杀</Trans>,
        headerLabel: t`首杀`,
        truncate: true,
        cell: (duel) => index.get(duel.killerId)?.name ?? duel.killerId,
      },
      {
        id: 'victim',
        header: <Trans context="duel-column">被击杀</Trans>,
        headerLabel: t`被击杀`,
        truncate: true,
        cell: (duel) => index.get(duel.victimId)?.name ?? duel.victimId,
      },
      {
        id: 'weapon',
        header: <Trans>武器</Trans>,
        headerLabel: t`武器`,
        truncate: true,
        cell: (duel) => (duel.weapon === null ? NO_VALUE : formatWeaponName(duel.weapon)),
      },
      {
        id: 'marks',
        header: <Trans>标记</Trans>,
        headerLabel: t`标记`,
        cell: (duel) => <DuelMarks headshot={duel.headshot} penetrated={duel.penetrated} />,
      },
      {
        id: 'timecode',
        header: <Trans>时间码</Trans>,
        headerLabel: t`时间码`,
        variant: 'numeric',
        cell: (duel) => formatTickTimecode(duel.tick, tickRate),
      },
      {
        id: 'locate',
        headerLabel: t`定位`,
        align: 'end',
        hideable: false,
        width: onAddDuel === undefined ? '86px' : '176px',
        cell: (duel) => (
          <span className="inline-flex items-center justify-end gap-1.5">
            <Button variant="ghost" size="sm" onClick={() => onLocate(duel)}>
              {/* Untagged, so it shares `EvidenceRow`'s 「定位」 catalogue entry —
                  it is the same product action seeking the same playhead. */}
              <Trans>定位</Trans>
            </Button>
            {onAddDuel === undefined ? null : (
              <Button
                variant="secondary"
                size="sm"
                data-duel-add-opening={duel.eventId}
                disabled={addToVideo?.disabled === true}
                {...(addToVideo?.disabledReason === undefined
                  ? {}
                  : { disabledReason: addToVideo.disabledReason })}
                onClick={() => onAddDuel(duel)}
              >
                <Trans>加入作品</Trans>
              </Button>
            )}
          </span>
        ),
      },
    ],
    [index, tickRate, onLocate, addToVideo?.disabled, addToVideo?.disabledReason, onAddDuel],
  );

  return (
    <DataTable
      /* The panel already draws the rule; the cap keeps both axes of the
         scroll inside the table's own container (§10.3). */
      className="max-h-96"
      caption={<Trans>每个回合的首杀对决</Trans>}
      columns={columns}
      rows={duels}
      rowId={(duel) => String(duel.round)}
      rowLabel={(duel) => `R${String(duel.round)}`}
      activeRowId={activeRound === null ? null : String(activeRound)}
      onRowActivate={(_rowId, duel) => onSelectRound(duel)}
    />
  );
}

function DuelMarks({
  headshot,
  penetrated,
}: {
  readonly headshot: boolean;
  readonly penetrated: boolean;
}) {
  if (!headshot && !penetrated) return <span className="text-neutral-500">{NO_VALUE}</span>;
  return (
    <span className="flex flex-wrap items-center gap-1">
      {headshot ? (
        <Badge variant="accent">
          <Trans>爆头</Trans>
        </Badge>
      ) : null}
      {penetrated ? (
        <Badge variant="neutral">
          <Trans>穿墙</Trans>
        </Badge>
      ) : null}
    </span>
  );
}

/* ── the pair panel ──────────────────────────────────────────────────────── */

export interface PairKillListProps {
  readonly killerName: string;
  readonly victimName: string;
  readonly kills: readonly PairKill[];
  readonly tickRate: number;
  readonly onLocate: (kill: PairKill) => void;
  readonly addToVideo?: MatchVideoAction | undefined;
  readonly onAddKill?: ((kill: PairKill) => void) | undefined;
  readonly onBack?: (() => void) | undefined;
}

/**
 * 「Kael → Sable 的 7 次交手」.
 *
 * The artboard's 距离 and 位置 columns are absent: neither is on the wire for a
 * kill event, and a column that is always empty is the same lie as a silent
 * truncation (§10.4).
 */
export function PairKillList({
  killerName,
  victimName,
  kills,
  tickRate,
  onLocate,
  addToVideo,
  onAddKill,
  onBack,
}: PairKillListProps) {
  return (
    <section data-duel-pair="" className="flex min-w-0 flex-col border border-divider">
      <div className="flex h-[var(--h-thead)] flex-none items-center justify-between gap-2 border-b border-divider px-2.5">
        <span className="min-w-0 truncate font-heading text-xs tracking-widest text-neutral-700">
          <Trans>
            {killerName} → {victimName} 的 {kills.length} 次交手
          </Trans>
        </span>
        {onBack === undefined ? null : (
          <Button variant="ghost" size="sm" onClick={onBack}>
            <Trans>返回全部对位</Trans>
          </Button>
        )}
      </div>
      {kills.length === 0 ? (
        <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
          <Trans>这份分析没有逐条击杀事件，所以列不出这一对的交手。</Trans>
        </p>
      ) : (
        <ul className="max-h-80 list-none overflow-y-auto overscroll-y-contain">
          {kills.map((kill) => (
            <li
              key={kill.eventId}
              className="flex h-[var(--h-row-compact)] items-center gap-3 border-b border-divider px-2.5 text-sm"
            >
              <span className="w-13 flex-none font-mono text-xs text-neutral-700">
                <Trans>R{kill.round}</Trans>
              </span>
              <span className="min-w-0 flex-1 truncate">
                {kill.weapon === null ? NO_VALUE : formatWeaponName(kill.weapon)}
              </span>
              <DuelMarks headshot={kill.headshot} penetrated={kill.penetrated} />
              <span className="flex-none font-mono text-xs text-neutral-700">
                {formatTickTimecode(kill.tick, tickRate)}
              </span>
              <Button variant="ghost" size="sm" onClick={() => onLocate(kill)}>
                <Trans>定位</Trans>
              </Button>
              {onAddKill === undefined ? null : (
                <Button
                  variant="secondary"
                  size="sm"
                  data-duel-add-kill={kill.eventId}
                  disabled={addToVideo?.disabled === true}
                  {...(addToVideo?.disabledReason === undefined
                    ? {}
                    : { disabledReason: addToVideo.disabledReason })}
                  onClick={() => onAddKill(kill)}
                >
                  <Trans>加入作品</Trans>
                </Button>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

export interface MatchupListProps {
  readonly matchups: readonly PlayerMatchupInsightRecord[];
  readonly index: ReadonlyMap<string, RosterEntry>;
  readonly onSelectOpponent: (opponentId: string) => void;
  readonly activeOpponentId: string | null;
}

/** 「Kael 的对位」 — every opponent, strongest first. */
export function MatchupList({
  matchups,
  index,
  onSelectOpponent,
  activeOpponentId,
}: MatchupListProps) {
  return (
    <ul className="max-h-80 list-none overflow-y-auto overscroll-y-contain">
      {matchups.map((matchup) => {
        const name = index.get(matchup.opponent_id)?.name ?? matchup.opponent_id;
        const active = matchup.opponent_id === activeOpponentId;
        return (
          <li key={matchup.opponent_id}>
            <MenuItem
              active={active}
              data-duel-opponent={matchup.opponent_id}
              aria-current={active ? 'true' : undefined}
              onClick={() => onSelectOpponent(matchup.opponent_id)}
              className={cn(
                'border-b border-divider px-2.5',
                active
                  ? 'shadow-[inset_2px_0_0_var(--color-accent)]'
                  : 'hover:bg-surface',
              )}
            >
              <span className="min-w-0 flex-1 truncate">{name}</span>
              <span className="flex-none font-mono text-xs">
                <Trans>
                  {matchup.kills} 杀 / {matchup.deaths} 死
                </Trans>
              </span>
            </MenuItem>
          </li>
        );
      })}
    </ul>
  );
}
