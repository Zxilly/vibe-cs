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
import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';

import { useMatchAnalysis } from '../../../../data/match';
import { cn } from '../../../../design/cn';
import { DataTable, Empty, type DataTableColumn } from '../../../../design/data';
import { Button, Seg, Badge } from '../../../../design/primitives';
import { formatTickTimecode, formatWeaponName } from '../../../../domain/match';
import type { PlayerMatchupInsightRecord } from '../../../../shared/desktop/dto';
import type { AnalysisWorkspace } from '../../../../shared/desktop/viewModels';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchViewModule, MatchViewProps } from '../viewContract';
import {
  cellWashPercent,
  duelMatrix,
  matchupsAgainst,
  pairKills,
  rosterIndex,
  type DuelMatrix,
  type DuelMatrixRow,
  type PairKill,
  type RosterEntry,
} from './duelsModel';
import { openingEvidence, type OpeningDuel } from './openingEvidence';
import { formatFixed, NO_VALUE, teamNames } from './playersModel';
import { SelectedRoundLine, useAnalysisGate, ViewFrame, ViewPanel } from './viewChrome';

const NO_ROUNDS: AnalysisWorkspace['rounds'] = [];

/* ── pieces ──────────────────────────────────────────────────────────────── */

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
}

/** 首杀对决 — one row per round that had an attributed first kill. */
export function OpeningDuelTable({
  duels,
  index,
  tickRate,
  activeRound,
  onSelectRound,
  onLocate,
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
        hideable: false,
        width: '86px',
        cell: (duel) => (
          <Button variant="ghost" size="sm" onClick={() => onLocate(duel)}>
            {/* Untagged, so it shares `EvidenceRow`'s 「定位」 catalogue entry —
                it is the same product action seeking the same playhead. */}
            <Trans>定位</Trans>
          </Button>
        ),
      },
    ],
    [index, tickRate, onLocate],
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
            <button
              type="button"
              data-duel-opponent={matchup.opponent_id}
              aria-current={active ? 'true' : undefined}
              onClick={() => onSelectOpponent(matchup.opponent_id)}
              className={
                active
                  ? 'flex h-[var(--h-row-compact)] w-full cursor-pointer items-center gap-3 border-b border-divider bg-accent-100 px-2.5 text-left text-sm shadow-[inset_2px_0_0_var(--color-accent)]'
                  : 'flex h-[var(--h-row-compact)] w-full cursor-pointer items-center gap-3 border-b border-divider px-2.5 text-left text-sm hover:bg-surface'
              }
            >
              <span className="min-w-0 flex-1 truncate">{name}</span>
              <span className="flex-none font-mono text-xs">
                <Trans>
                  {matchup.kills} 杀 / {matchup.deaths} 死
                </Trans>
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/* ── the body ────────────────────────────────────────────────────────────── */

type DuelMode = 'matrix' | 'opening';

interface DuelsSharedState {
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

function DuelsProvider({ children }: { readonly children: ReactNode }) {
  const [mode, setMode] = useState<DuelMode>('matrix');
  const [opponentId, setOpponentId] = useState<string | null>(null);
  const [rowTeamOverride, setRowTeamOverride] = useState<'A' | 'B' | null>(null);
  const value = useMemo<DuelsSharedState>(
    () => ({ provided: true, mode, setMode, opponentId, setOpponentId, rowTeamOverride, setRowTeamOverride }),
    [mode, opponentId, rowTeamOverride],
  );
  return <DuelsContext.Provider value={value}>{children}</DuelsContext.Provider>;
}

function useDuelsState(): DuelsSharedState {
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

function strongestMatrixPair(matrix: DuelMatrix): {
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

function DuelsBody({ demoId, context, updateContext }: MatchViewProps) {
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
                updateContext({ view: 'replay', round: duel.round, tick: duel.tick })
              }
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
          onLocate={(kill) => updateContext({ view: 'replay', round: kill.round, tick: kill.tick })}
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

/* ── the Inspector ───────────────────────────────────────────────────────── */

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

function DuelsInspector({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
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
      return (
        <MatchInspectorPanel
          title={<Trans>首杀 · 第 {selectedDuel.round} 回合</Trans>}
          summary={`${killerName} → ${victimName}`}
          addToVideo={duelDisabledAction}
          hideAddAction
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
            updateContext({ view: 'replay', round: kill.round, tick: kill.tick })
          }
          onBack={() => {
            setOpponentId(null);
            if (context.player === null) updateContext({ player: player.id });
          }}
        />
      )}
    </MatchInspectorPanel>
  );
}

export const DuelsView: MatchViewModule = {
  id: 'duels',
  inspectorMode: 'persistent',
  Body: DuelsBody,
  Inspector: DuelsInspector,
  Provider: DuelsProvider,
};
