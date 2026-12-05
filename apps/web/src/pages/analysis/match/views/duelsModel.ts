/*
 * pages/match/views — the arithmetic behind the 对位 matrix and pair details.
 *
 * Pure and React-free, so `duelsModel.test.ts` runs it in the `unit` project
 * with no tree and no client. Opening evidence is owned by `openingEvidence`
 * so Overview, Duels and Players apply one event-selection rule.
 *
 * ── Where the numbers come from, and what is deliberately absent ───────────
 *
 * The matrix is `insights.matchups` (`PlayerMatchupInsightRecord`), which the
 * service derives in `crates/domain/src/insights.rs` from kill and damage
 * events with an identified attacker *and* target. It is directed and complete
 * in both directions: for every observed pair the service emits both
 * `(a → b)` and `(b → a)`, so `kills` and `deaths` on one record already
 * describe the whole exchange and nothing here has to pair records up.
 *
 * `availability.matchups` is the honest gate on all of it — when no attacker /
 * target pair could be decoded the list is empty *and* the capability carries
 * the reason, which the view prints instead of an empty grid.
 *
 * **There is no engagement geometry.** The supplement artboard draws a 「首杀方向」
 * plate beside the matrix, and `domain/map/EngagementLayer` would render it —
 * but an `Engagement` needs an attacker point and a victim point, and
 * `TimelineEvent` carries a single `position` with nothing saying whose it is.
 * A line drawn between one real point and one invented one is a fabricated
 * measurement (`describeEngagement` would print a bearing and a distance off
 * it), so this module derives no world geometry and the view draws no map. The
 * gap is reported rather than papered over.
 *
 * Likewise the artboard's per-duel 距离 and 位置 columns: neither is on the
 * wire, so `PairKill` does not have them.
 */

import type {
  AnalysisInsightsRecord,
  PlayerMatchupInsightRecord,
  TimelineEvent,
} from '../../../../shared/desktop/dto';
import type { AnalysisWorkspace, RoundSummary } from '../../../../shared/desktop/viewModels';

/* ── the roster ──────────────────────────────────────────────────────────── */

/** One player, reduced to what a matrix axis and a duel row need to name them. */
export interface RosterEntry {
  readonly id: string;
  readonly name: string;
  readonly team: 'A' | 'B';
}

/**
 * One side of the match, most kills first.
 *
 * The artboard orders both axes by impact rather than alphabetically, and ties
 * break on the name so the order is stable across refetches — an axis that
 * reshuffles when nothing changed makes the matrix unreadable.
 */
export function roster(
  analysis: AnalysisWorkspace | undefined,
  team: 'A' | 'B',
): readonly RosterEntry[] {
  if (analysis === undefined) return [];
  return analysis.players
    .filter((player) => player.team === team)
    .slice()
    .toSorted((left, right) => right.kills - left.kills || left.name.localeCompare(right.name))
    .map((player) => ({ id: player.id, name: player.name, team }));
}

/** Every player of the match by id — the lookup the tables name ids through. */
export function rosterIndex(analysis: AnalysisWorkspace | undefined): ReadonlyMap<string, RosterEntry> {
  const index = new Map<string, RosterEntry>();
  for (const player of analysis?.players ?? []) {
    index.set(player.id, { id: player.id, name: player.name, team: player.team });
  }
  return index;
}

/* ── the matrix ──────────────────────────────────────────────────────────── */

export interface DuelMatrixCell {
  readonly opponent: RosterEntry;
  /** Kills the row player took off this opponent. */
  readonly kills: number;
  /** Kills this opponent took off the row player — the mirror of the above. */
  readonly deaths: number;
  readonly headshotKills: number;
}

export interface DuelMatrixRow {
  readonly player: RosterEntry;
  readonly cells: readonly DuelMatrixCell[];
  /** 合计 — the sum across the listed opponents, not the player's total kills. */
  readonly kills: number;
}

export interface DuelMatrix {
  readonly rows: readonly DuelMatrixRow[];
  readonly columns: readonly RosterEntry[];
  /** The largest cell, which the wash is scaled against. */
  readonly maxKills: number;
}

function pairKey(playerId: string, opponentId: string): string {
  // `\u0000` cannot occur in a steam id, so no two pairs can collide by
  // concatenation the way `a` + `bc` and `ab` + `c` would.
  return `${playerId}\u0000${opponentId}`;
}

function matchupIndex(
  insights: AnalysisInsightsRecord | undefined,
): ReadonlyMap<string, PlayerMatchupInsightRecord> {
  const index = new Map<string, PlayerMatchupInsightRecord>();
  for (const matchup of insights?.matchups ?? []) {
    index.set(pairKey(matchup.player_id, matchup.opponent_id), matchup);
  }
  return index;
}

/**
 * The 对位矩阵: one row per player of `rowTeam`, one column per player of the
 * other side.
 *
 * Rows and columns are the *roster*, not the pairs that happen to appear in
 * `matchups` — a pair that never met is a real 0 in this grid (they were both
 * on the server for the whole match), which is the one place in this workspace
 * where a zero is a measurement rather than a missing field. A roster member
 * with no matchup record at all still gets a row, so the grid stays rectangular.
 */
export function duelMatrix(analysis: AnalysisWorkspace | undefined, rowTeam: 'A' | 'B'): DuelMatrix {
  const rowPlayers = roster(analysis, rowTeam);
  const columns = roster(analysis, rowTeam === 'A' ? 'B' : 'A');
  const index = matchupIndex(analysis?.insights);

  let maxKills = 0;
  const rows = rowPlayers.map((player) => {
    const cells = columns.map((opponent) => {
      const matchup = index.get(pairKey(player.id, opponent.id));
      const kills = matchup?.kills ?? 0;
      if (kills > maxKills) maxKills = kills;
      return {
        opponent,
        kills,
        deaths: matchup?.deaths ?? 0,
        headshotKills: matchup?.headshot_kills ?? 0,
      };
    });
    return {
      player,
      cells,
      kills: cells.reduce((total, cell) => total + cell.kills, 0),
    };
  });

  return { rows, columns, maxKills };
}

/**
 * The artboard's densest cell is `--color-accent` at 34% over the canvas. The
 * wash is *redundant*: every cell prints its own number, so the grid survives
 * greyscale and the §6.2 line 「不要用颜色单独承载含义」 holds.
 */
export const MAX_CELL_WASH_PERCENT = 34;

/** 0 when there is nothing to compare against — a flat grid, not a black one. */
export function cellWashPercent(kills: number, maxKills: number): number {
  if (kills <= 0 || maxKills <= 0) return 0;
  return Math.round((kills / maxKills) * MAX_CELL_WASH_PERCENT);
}

function isAttributedKill(
  event: TimelineEvent,
): event is TimelineEvent & { actor: string; target: string } {
  return event.kind === 'kill' && event.actor !== null && event.target !== null;
}
/**
 * Whether the analysis carries a kill event stream at all.
 *
 * Every derivation in this file that walks `rounds[].events` is worthless
 * without one, and the difference matters: no events means 「这份分析没有事件
 * 流」, which is a different sentence from 「这一场没有首杀」. Views ask this
 * before they render a zero.
 */
export function hasKillEvents(rounds: readonly RoundSummary[]): boolean {
  return rounds.some((round) => round.events.some(isAttributedKill));
}

/* ── one pair's exchanges ────────────────────────────────────────────────── */

/** One kill inside a pair, ordered by tick. 距离 and 位置 are not on the wire. */
export interface PairKill {
  readonly eventId: string;
  readonly round: number;
  readonly tick: number;
  readonly weapon: string | null;
  readonly headshot: boolean;
  readonly penetrated: boolean;
}

export function pairKills(
  rounds: readonly RoundSummary[],
  killerId: string,
  victimId: string,
): readonly PairKill[] {
  const kills: PairKill[] = [];
  for (const round of rounds) {
    for (const event of round.events) {
      if (!isAttributedKill(event)) continue;
      if (event.actor !== killerId || event.target !== victimId) continue;
      kills.push({
        eventId: event.id,
        round: round.number,
        tick: event.tick,
        weapon: event.weapon,
        headshot: event.headshot,
        penetrated: event.penetrated,
      });
    }
  }
  return kills.toSorted((left, right) => left.tick - right.tick);
}

/**
 * One player's matchups against the *other* side, strongest first.
 *
 * Teammates are dropped rather than shown at zero: `derive_matchups` emits a
 * record for any decoded attacker / target pair, and friendly fire puts
 * teammates in that set. The ordering repeats what `matchupsForPlayer` in
 * `features/analysis` already settled on — kills first, damage as the
 * tiebreaker — so the two surfaces rank the same duel the same way while both
 * exist.
 */
export function matchupsAgainst(
  insights: AnalysisInsightsRecord | undefined,
  playerId: string,
  index: ReadonlyMap<string, RosterEntry>,
): readonly PlayerMatchupInsightRecord[] {
  const team = index.get(playerId)?.team;
  return (insights?.matchups ?? [])
    .filter((matchup) => {
      if (matchup.player_id !== playerId) return false;
      const opponent = index.get(matchup.opponent_id);
      return opponent === undefined || team === undefined || opponent.team !== team;
    })
    .slice()
    .toSorted(
      (left, right) =>
        right.kills - left.kills ||
        right.damage_dealt - left.damage_dealt ||
        left.opponent_id.localeCompare(right.opponent_id),
    );
}
