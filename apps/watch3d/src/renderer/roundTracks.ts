import type { FrameTimeline } from '../cstv/FrameTimeline';
import type { SandboxFrame, TeamSide, Vec3 } from '../types/sandbox';
import type { FloorRange } from './floors';

export interface Track {
  id: string;
  team?: TeamSide;
  points: Vec3[];
  tip: Vec3;
  time: number;
}

function distanceSq(a: Vec3, b: Vec3) {
  return (a.x - b.x) ** 2 + (a.y - b.y) ** 2 + (a.z - b.z) ** 2;
}

/** Derive paths from decoded ticks, never from the render cadence. Seeking
 * forward thus includes throws that finished entirely between two pictures.
 * Positions point at individual snapshots, not their entire parent frames. */
export class RoundTracks {
  readonly movement: Track[] = [];
  readonly throws: Track[] = [];
  readonly deaths = new Map<string, { team: TeamSide; position: Vec3 }>();
  private readonly current = new Map<string, Track>();
  private range?: FloorRange;
  private score?: SandboxFrame['score'];
  private time = -Infinity;

  clear() {
    this.movement.length = this.throws.length = 0;
    this.deaths.clear();
    this.current.clear();
    this.time = -Infinity;
  }

  advance(frame: SandboxFrame, timeline: FrameTimeline | undefined, range: FloorRange) {
    const { score, matchTimeSec } = frame;
    if (matchTimeSec < this.time || this.range !== range ||
        !this.sameRound(score)) this.clear();
    this.score = score;
    this.range = range;
    if (this.time === matchTimeSec) return;
    if (timeline) timeline.forEachBetween(this.time, matchTimeSec, this.record);
    else this.record(frame);
  }

  private sameRound(score: SandboxFrame['score']) {
    const previous = this.score;
    return previous && previous.mapName === score.mapName && previous.roundNumber === score.roundNumber &&
      (previous.roundPhase === 'warmup') === (score.roundPhase === 'warmup');
  }

  private record = (frame: SandboxFrame) => {
    if (!this.sameRound(frame.score)) {
      // A match restart can reuse the same map and round number.
      if (this.time !== -Infinity) this.clear();
      return;
    }
    const now = frame.matchTimeSec;
    for (const p of frame.players) {
      if (p.alive) {
        this.deaths.delete(p.id);
        this.append(this.movement, p.id, p.team, p.position, now);
      } else if (!this.deaths.has(p.id)) {
        // A dead pawn can subsequently follow a spectator. Pin the first
        // death position instead of following it around the map.
        this.deaths.set(p.id, { team: p.team, position: p.position });
        this.current.delete(p.id);
      }
    }
    for (const g of frame.grenades) this.append(this.throws, g.id, g.throwerTeam, g.position, now);
    this.time = now;
  };

  private append(paths: Track[], id: string, team: TeamSide | undefined, point: Vec3, now: number) {
    if (point.z < this.range!.minZ || point.z >= this.range!.maxZ) return;
    const path = this.current.get(id);
    const grenade = paths === this.throws;
    const elapsed = now - this.time;
    // Never join respawns, missing ticks, teleports or a detour on another floor.
    if (!path || path.time !== this.time || elapsed > .5 || (path.team && team && path.team !== team) ||
        distanceSq(path.tip, point) > ((grenade ? 1800 : 600) * Math.max(elapsed, .05)) ** 2) {
      const next = { id, team, points: [point], tip: point, time: now };
      this.current.set(id, next);
      paths.push(next);
      return;
    }
    // Ignore sub-pixel jitter, retaining the exact endpoint for the next tick.
    path.team ??= team;
    if (distanceSq(path.points.at(-1)!, point) >= (grenade ? 6 : 16) ** 2) path.points.push(point);
    path.tip = point;
    path.time = now;
  }
}
