import { TeamNumber, type DemoReader, type EntityMode } from 'cs2parser/browser';
import type { TeamSide } from '../types/sandbox';

// The lightweight demo scanner sees game rules and events even for rounds
// that are no longer present in the decoded frame buffer.
export interface DemoRound {
  number: number;
  start: number;
  plant?: number;
  end?: number;
  winner?: TeamSide;
}

export function indexRounds(reader: DemoReader<typeof EntityMode.GAME_RULES>) {
  const rounds: DemoRound[] = [];
  const { gameEvents } = reader;
  function activeRound(ended = false) {
    const rules = reader.gameRules;
    if (!rules || rules.isWarmup) return;
    // A recording can open during a round, without its round_start event.
    // Tick 0 is clamped to the actual recording origin in the scrubber.
    // A round_end packet can already include the finished round in its count.
    if (!rounds.length) rounds.push({ number: ended ? Math.max(1, rules.roundsPlayed) : rules.roundsPlayed + 1, start: 0 });
    return rounds.at(-1);
  }

  gameEvents.on('round_start', () => {
    const rules = reader.gameRules;
    if (!rules || rules.isWarmup) return;
    const start = Math.max(0, reader.currentTick);
    if (rounds.at(-1)?.start === start) rounds.pop();
    rounds.push({ number: rules.roundsPlayed + 1, start });
  });
  gameEvents.on('round_freeze_end', () => activeRound());
  gameEvents.on('bomb_planted', () => {
    const round = activeRound();
    if (round) round.plant = reader.currentTick;
  });
  gameEvents.on('round_end', ({ winner }) => {
    const round = activeRound(true);
    if (!round) return;
    round.end = reader.currentTick;
    if (winner === TeamNumber.CounterTerrorists) round.winner = 'CT';
    if (winner === TeamNumber.Terrorists) round.winner = 'T';
  });
  return rounds;
}
