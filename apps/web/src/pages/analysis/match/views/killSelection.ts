import { formatWeaponName } from '../../../../domain/match';
import type { MatchVideoSelection } from '../viewContract';

/**
 * Core engagement span around a single kill tick before `collectedClip.ts`
 * applies `CAPTURE_PRE_ROLL_SECONDS` (1.5s) and `CAPTURE_POST_ROLL_SECONDS` (1.0s),
 * yielding a 5.0s clip (3.0s pre-kill buildup, 2.0s post-kill follow-through).
 */
export const KILL_EVENT_LEAD_SECONDS = 1.5;
export const KILL_EVENT_TRAIL_SECONDS = 1.0;

export function killClipSelection({
  evidenceId,
  round,
  tick,
  tickRate,
  killerId,
  killerName,
  victimName,
  weapon,
  roundStartTick,
  roundEndTick,
}: {
  readonly evidenceId: string;
  readonly round: number;
  readonly tick: number;
  readonly tickRate: number;
  readonly killerId: string;
  readonly killerName: string | null;
  readonly victimName: string | null;
  readonly weapon: string | null;
  readonly roundStartTick?: number | undefined;
  readonly roundEndTick?: number | undefined;
}): MatchVideoSelection {
  const rate = tickRate > 0 ? tickRate : 64;
  const rawStart = Math.max(0, Math.round(tick - KILL_EVENT_LEAD_SECONDS * rate));
  const rawEnd = Math.round(tick + KILL_EVENT_TRAIL_SECONDS * rate);
  const floor = roundStartTick === undefined ? 0 : Math.max(0, roundStartTick);
  const startTick = Math.min(tick, Math.max(floor, rawStart));
  const unclampedEnd = roundEndTick === undefined || roundEndTick <= startTick
    ? rawEnd
    : Math.min(roundEndTick, rawEnd);
  const endTick = Math.max(startTick + Math.max(1, Math.round(0.25 * rate)), unclampedEnd);
  const actor = killerName ?? killerId;
  const victimPart = victimName === null || victimName === '' ? '' : ` → ${victimName}`;
  const weaponPart = weapon === null || weapon === '' ? '' : ` · ${formatWeaponName(weapon)}`;
  return {
    evidenceId,
    round,
    playerId: killerId,
    tickRate: rate,
    startTick,
    endTick,
    label: `R${String(round)} ${actor}${victimPart}${weaponPart}`,
  };
}
