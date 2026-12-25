import type { SandboxFrame, SandboxPlayer, Vec3 } from '../types/sandbox';
import { floorAt, type MapFloor } from './floors.ts';

export interface DirectorShot {
  id: string;
  position: Vec3;
  yaw?: number;
  distance: number; // Source units, independent of the map's normalization.
}

function follow(player: SandboxPlayer): DirectorShot {
  return { id: player.id, position: player.position, yaw: player.yaw, distance: 1050 };
}

function engagement(players: SandboxPlayer[], floors: MapFloor[]) {
  let nearest = 900;
  let shot: DirectorShot | undefined;
  for (const ct of players) {
    if (ct.team !== 'CT') continue;
    for (const t of players) {
      if (t.team !== 'T') continue;
      const a = ct.position, b = t.position;
      if (floors.length > 1 && floorAt(floors, a.z) !== floorAt(floors, b.z)) continue;
      const distance = Math.hypot(a.x - b.x, a.y - b.y, a.z - b.z);
      if (distance >= nearest) continue;
      nearest = distance;
      shot = {
        id: `pair:${ct.id}:${t.id}`,
        position: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, z: (a.z + b.z) / 2 },
        yaw: Math.atan2(b.y - a.y, b.x - a.x) * 180 / Math.PI,
        distance: Math.max(1050, distance * 1.85),
      };
    }
  }
  return shot;
}

function utility(frame: SandboxFrame): DirectorShot | undefined {
  const grenade = frame.grenades.find(g => !g.detonated);
  if (grenade) return { id: `grenade:${grenade.id}`, position: grenade.position, distance: 1400 };
  const fresh = ({ startTick, endTick }: { startTick: number; endTick: number }) =>
    startTick <= frame.tick && frame.tick < Math.min(endTick, startTick + 2.5 * frame.tickRate);
  const smoke = frame.smokes.find(fresh);
  if (smoke) return { id: `smoke:${smoke.id}`, position: smoke.position, distance: 1300 };
  const fire = frame.infernos.find(f => fresh(f) && f.positions.length);
  if (fire) return { id: `fire:${fire.id}`, position: fire.positions[0], distance: 1300 };
}

export class DirectorTracker {
  private shot?: DirectorShot;
  private since = 0;
  private previous?: SandboxFrame;

  reset() {
    this.previous = this.shot = undefined;
  }

  track(frame: SandboxFrame, floors: MapFloor[]): DirectorShot | undefined {
    const { observer, players, bomb, matchTimeSec: now } = frame;
    if (observer) {
      this.reset();
      const target = players.find(p => p.id === observer.targetPlayerId);
      if (observer.mode !== 4 && target) return follow(target);
      if (observer.position) return { id: 'roaming', position: observer.position, yaw: observer.yaw, distance: 1450 };
    }

    const last = this.previous;
    if (!last || last.score.mapName !== frame.score.mapName || last.score.roundNumber !== frame.score.roundNumber
      || now < last.matchTimeSec || now - last.matchTimeSec > 2) this.reset();
    const alive = players.filter(p => p.alive);
    const kill = frame.killFeed?.findLast(k => k.tick <= frame.tick && frame.tick - k.tick <= 2.5 * frame.tickRate);
    const killer = kill && (alive.find(p => p.name === kill.attackerName && p.team === kill.attackerTeam)
      ?? players.find(p => p.name === kill.victimName && p.team === kill.victimTeam));
    const planter = alive.find(p => p.isPlanting);
    const objective = planter ?? alive.find(p => p.isDefusing);
    const planted = bomb?.state === 'planted';
    const newKill = killer && kill.id !== this.previous?.killFeed?.at(-1)?.id;
    const newPlant = this.previous && ((planted && this.previous.bomb?.state !== 'planted')
      || (planter && !this.previous.players.some(p => p.isPlanting)));
    this.previous = frame;

    const shooter = alive.find(p => p.isShooting);
    const action = newKill ? killer : newPlant ? planter : killer ?? shooter ?? objective;
    const next = action ? follow(action) : planted ? { id: 'bomb', position: bomb.position, distance: 1300 }
      : engagement(alive, floors) ?? utility(frame);
    // A burst often lasts only a few ticks. Keep following its actor during the hold.
    const current = this.shot;
    if (current && now - this.since < 2 && !newKill && !newPlant && next?.id !== current.id) {
      const held = alive.find(p => p.id === current.id);
      if (held) this.shot = follow(held);
      return this.shot;
    }
    if (next?.id !== this.shot?.id || newKill || newPlant) this.since = now;
    this.shot = next;
    return next;
  }
}
