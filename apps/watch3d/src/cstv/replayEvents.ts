import type { FrameTimeline } from './FrameTimeline';
import type { DemoRound } from './demoRounds';
import type { GrenadeType, SandboxFrame, SandboxKillEvent, TeamSide } from '../types/sandbox';

// Keep future outcomes out of the DOM, including tooltips and screen readers.
export function roundStatus(round: DemoRound, tick: number) {
  return {
    planted: round.plant !== undefined && tick >= round.plant,
    winner: round.end !== undefined && tick >= round.end ? round.winner : undefined,
  };
}

interface EventBase {
  id: string;
  time: number;
  round: number;
  name: string;
  team?: TeamSide;
  playerId?: string;
}

type Throw = Omit<EventBase, 'time'> & { type: GrenadeType; thrownAt: number };
export type ReplayEvent =
  | EventBase & { kind: 'kill'; kill: SandboxKillEvent; victimId?: string }
  | Throw & { kind: 'grenade'; time: number };

function playerId(frame: SandboxFrame, name: string, team?: TeamSide) {
  const matches = frame.players.filter(p => p.name === name && (!team || p.team === team));
  return matches.length === 1 ? matches[0].id : undefined;
}

class EventIndex {
  cursor?: SandboxFrame;
  events: ReplayEvent[] = [];
  visible: readonly ReplayEvent[] = [];
  throws = new Map<string, Throw>();

  visit(frame: SandboxFrame) {
    const previous = this.cursor;
    this.cursor = frame;
    const { score, matchTimeSec: time } = frame;
    const round = score.roundNumber;
    if (round !== previous?.score.roundNumber) this.throws.clear();
    if (score.roundPhase === 'warmup') return;
    for (const kill of frame.killFeed ?? []) {
      // Each kill stays on the feed for six seconds. Consume only new ticks.
      if (kill.tick <= (previous?.tick ?? frame.tick - 1) || kill.tick > frame.tick) continue;
      const { attackerName: name, attackerTeam: team } = kill;
      this.events.push({
        kind: 'kill', id: 'kill:' + kill.id, time: kill.tick / frame.tickRate, round, name, team, kill,
        playerId: playerId(frame, name, team), victimId: playerId(frame, kill.victimName, kill.victimTeam),
      });
    }
    for (const g of frame.grenades) {
      if (!this.throws.has(g.id) && g.throwerName) {
        this.throws.set(g.id, {
          id: 'grenade:' + g.id, round, type: g.type, thrownAt: time,
          name: g.throwerName, team: g.throwerTeam, playerId: playerId(frame, g.throwerName, g.throwerTeam),
        });
      }
      if (g.detonated) this.land(g.id, time);
    }
    // Smoke projectiles turn into clouds with the same entity and serial.
    // An entity simply disappearing is not evidence that it detonated.
    for (const smoke of frame.smokes) this.land(smoke.id, time);
  }

  land(id: string, time: number) {
    const grenade = this.throws.get(id);
    if (!grenade) return;
    this.events.push({ ...grenade, kind: 'grenade', time });
    this.throws.delete(id);
  }
}

const indices = new WeakMap<FrameTimeline, EventIndex>();
const empty: readonly ReplayEvent[] = [];

// The dock and event popover share one incremental index. Keep its high-water
// mark on rewind, but expose only the prefix already seen at this playhead.
export function replayEvents(timeline: FrameTimeline, through: number): readonly ReplayEvent[] {
  const first = timeline.first;
  if (!first || through < first.matchTimeSec) return empty;
  let index = indices.get(timeline);
  const cursor = index?.cursor;
  if (!index || !cursor || timeline.atTick(cursor.tick) !== cursor) {
    index = new EventIndex();
    indices.set(timeline, index);
  }
  const after = index.cursor?.matchTimeSec ?? -Infinity;
  if (through > after && index.cursor !== timeline.last) {
    timeline.forEachBetween(after, through, frame => index.visit(frame));
  }
  const { events, visible } = index;
  while (events.length && events[0].time < first.matchTimeSec) events.shift();
  const count = events.findLastIndex(event => event.time <= through) + 1;
  if (count !== visible.length || events[count - 1] !== visible[count - 1]) {
    index.visible = events.slice(0, count);
  }
  return index.visible;
}
