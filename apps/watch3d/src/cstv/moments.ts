import type { FrameTimeline } from './FrameTimeline';
import type { SandboxKillEvent, SandboxPlayer } from '../types/sandbox';

type Moment = {
  time: number;
  round: number;
  kill?: SandboxKillEvent;
};

// Snapshot the buffer when the search opens. Never expose events beyond the
// playhead (the decoder typically runs several seconds ahead of the video).
export function recentMoments(timeline: FrameTimeline, through: number) {
  const moments: Moment[] = [];
  const kills = new Set<string>();
  const first = timeline.first;
  if (!first) return moments;
  let previous = first.score;
  timeline.forEachBetween(-Infinity, through, frame => {
    const { score, matchTimeSec, tickRate } = frame;
    const round = score.roundNumber;
    if (score.roundPhase === 'live' && previous.roundPhase === 'freezetime') {
      moments.push({ time: matchTimeSec, round });
    }
    previous = score;
    if (score.roundPhase === 'warmup') return;
    for (const kill of frame.killFeed ?? []) {
      const time = kill.tick / tickRate;
      if (time < first.matchTimeSec || time > through || kills.has(kill.id)) continue;
      kills.add(kill.id);
      moments.push({ time, round, kill });
    }
  });
  return moments.reverse();
}

export function searchAnalysis(players: SandboxPlayer[], moments: Moment[], query: string) {
  const terms = query.trim().toLowerCase().split(/\s+/);
  const matches = (text: string) => terms.every(term => text.toLowerCase().includes(term));
  return [
    ...players.filter(p => matches(p.name + ' ' + p.team)).map(player => ({ kind: 'player' as const, player })),
    ...moments.filter(({ round, kill }) => matches(`R${round} 回合${round} ` + (kill
      ? `${kill.attackerName} ${kill.victimName} ${kill.weapon} kill 击杀 ${kill.headshot ? 'hs headshot 爆头' : ''}`
      : 'round start 开局'))).map(moment => ({ kind: 'moment' as const, ...moment })),
  ];
}
