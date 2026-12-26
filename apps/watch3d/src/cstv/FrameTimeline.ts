import type { SandboxFrame, Vec3 } from '../types/sandbox';

function blend(a: Vec3, b: Vec3, f: number): Vec3 {
  return { x: a.x + (b.x - a.x) * f, y: a.y + (b.y - a.y) * f, z: a.z + (b.z - a.z) * f };
}

function interpolate(a: SandboxFrame, b: SandboxFrame, f: number): SandboxFrame {
  const dt = b.matchTimeSec - a.matchTimeSec;
  if (dt <= 0 || dt > 0.5 || a.score.roundNumber !== b.score.roundNumber) return a;
  const maxStepSq = (600 * Math.max(dt, 0.05)) ** 2;
  return {
    ...a,
    matchTimeSec: a.matchTimeSec + dt * f,
    serverTimeMs: a.serverTimeMs + (b.serverTimeMs - a.serverTimeMs) * f,
    players: a.players.map(p => {
      const next = b.players.find(q => q.id === p.id);
      if (!next || next.alive !== p.alive) return p;
      const dx = next.position.x - p.position.x;
      const dy = next.position.y - p.position.y;
      const dz = next.position.z - p.position.z;
      if (dx * dx + dy * dy + dz * dz > maxStepSq) return f >= 0.5 ? next : p;
      const turn = ((next.yaw - p.yaw + 540) % 360) - 180;
      const kick = p.cameraKick, end = next.cameraKick;
      // Interpolate decay, but never anticipate the next shot or hit.
      const decay = kick && end && p.health === next.health &&
        p.weaponAction?.startTick === next.weaponAction?.startTick;
      return { ...p, position: blend(p.position, next.position, f), yaw: p.yaw + turn * f,
        cameraKick: decay ? [
          kick[0] + (end[0] - kick[0]) * f,
          kick[1] + (end[1] - kick[1]) * f,
          kick[2] + (end[2] - kick[2]) * f,
        ] : kick,
        pitch: p.pitch + (next.pitch - p.pitch) * f };
    }),
    grenades: a.grenades.map(g => {
      const next = b.grenades.find(q => q.id === g.id);
      return next ? { ...g, position: blend(g.position, next.position, f) } : g;
    }),
  };
}

export class FrameTimeline {
  private frames: (SandboxFrame | undefined)[] = [];
  private head = 0;
  private count = 0;
  private readonly seconds: number;

  constructor(seconds = 600) { this.seconds = seconds; }

  get length() { return this.count; }
  get first() { return this.frames[this.head]; }
  get last() { return this.count ? this.at(this.count - 1) : undefined; }

  clear() {
    this.head = this.count = 0;
    this.frames = [];
  }

  private at(index: number) {
    return this.frames[(this.head + index) % this.frames.length]!;
  }

  push(frame: SandboxFrame) {
    const last = this.last;
    if (last && frame.tick < last.tick) return;
    if (!last) this.frames.length = Math.ceil(this.seconds * frame.tickRate) + 1;
    if (last?.tick === frame.tick) this.count--;
    while (this.count && (this.count === this.frames.length ||
      frame.matchTimeSec - this.at(0).matchTimeSec > this.seconds)) {
      this.frames[this.head] = undefined;
      this.head = (this.head + 1) % this.frames.length;
      this.count--;
    }
    this.frames[(this.head + this.count++) % this.frames.length] = frame;
  }

  atTime(seconds: number) { return this.lookup('matchTimeSec', seconds); }
  atTick(tick: number) { return this.lookup('tick', tick); }

  // Uninterpolated samples, including skips between animation frames. Logical
  // indices keep seeks and incremental reads identical across a ring wrap.
  forEachBetween(afterSec: number, throughSec: number, visit: (frame: SandboxFrame) => void) {
    for (let i = this.upperBound('matchTimeSec', afterSec); i < this.count; i++) {
      const frame = this.at(i);
      if (frame.matchTimeSec > throughSec) break;
      visit(frame);
    }
  }

  private upperBound(key: 'tick' | 'matchTimeSec', target: number) {
    let low = 0, high = this.count;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (this.at(mid)[key] <= target) low = mid + 1;
      else high = mid;
    }
    return low;
  }

  private lookup(key: 'tick' | 'matchTimeSec', target: number): SandboxFrame | null {
    if (!this.count) return null;
    const low = Math.max(0, this.upperBound(key, target) - 1);
    const a = this.at(low);
    if (low === this.count - 1 || target <= a[key]) return a;
    const b = this.at(low + 1);
    return interpolate(a, b, (target - a[key]) / (b[key] - a[key]));
  }
}
