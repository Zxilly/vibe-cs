import { i18n } from '@lingui/core';
import type { MapManifestEntry, SandboxFrame, SandboxTracer, Vec3 } from '../types/sandbox';

export type MapFloor = MapManifestEntry['floors'][number];
export type FloorMode = 'auto' | 'all' | number;
export interface FloorRange { minZ: number; maxZ: number }
export const ALL_HEIGHTS: FloorRange = { minZ: -Infinity, maxZ: Infinity };

// watch3d_export_nav.rs packs coverage in R, lowest walkable Z in G.
// Bound the underground complex independently of exterior walls and skybox.
export function lowerFootprint(
  { width, height, data }: Pick<ImageData, 'width' | 'height' | 'data'>,
  [x, y, right, top, z, high]: NonNullable<MapManifestEntry['navMaskBounds']>,
  split: number,
): [number, number, number, number] | undefined {
  const threshold = (split - z) * 255 / (high - z);
  let x0 = width, y0 = height, x1 = 0, y1 = 0;
  for (let row = 0; row < height; row++) {
    for (let col = 0; col < width; col++) {
      const i = (row * width + col) * 4;
      if (!data[i] || data[i + 1] >= threshold) continue;
      x0 = Math.min(x0, col);
      x1 = Math.max(x1, col + 1);
      y0 = Math.min(y0, row);
      y1 = row + 1;
    }
  }
  if (!x1) return;
  const dx = (right - x) / width, dy = (top - y) / height;
  const pad = 224; // retain perimeter walls and connecting stairs
  return [x + x0 * dx - pad, y + y0 * dy - pad, x + x1 * dx + pad, y + y1 * dy + pad];
}

// The exported extremes describe walkable ground, not the extent of the sky,
// projectiles or the slab below the lowest floor. Only internal splits clip.
export function floorRange(floors: MapFloor[], index: number | null): FloorRange {
  if (index === null || !floors[index]) return ALL_HEIGHTS;
  return {
    minZ: index === 0 ? -Infinity : floors[index].minZ,
    maxZ: floors[index + 1]?.minZ ?? Infinity,
  };
}

export function floorAt(floors: MapFloor[], z: number) {
  return Math.max(0, floors.findLastIndex(f => f.minZ <= z));
}

export function floorName(floor: MapFloor) {
  return floor.name === 'Lower' ? i18n._('下层') : floor.name === 'Upper' ? i18n._('上层') : floor.name;
}

// Follow the subject's feet, never the high orbit camera. Measure dwell in
// replay time so pausing on stairs or playing at 2x gives the same decision.
export class FloorTracker {
  private index: number | null = null;
  private pending?: number | null;
  private since = 0;
  private lastTime = -Infinity;
  private round = -1;
  private subject?: string;

  reset() {
    this.lastTime = -Infinity;
    this.index = null;
    this.pending = undefined;
    this.subject = undefined;
  }

  track(floors: MapFloor[], frame: SandboxFrame, focus?: { id: string; position: Vec3 }) {
    const now = frame.matchTimeSec;
    const next = focus ? floorAt(floors, focus.position.z) : null;
    // A camera cut to another player must reveal that player even when paused.
    if ((focus && focus.id !== this.subject) || now < this.lastTime || now - this.lastTime > 1
      || this.round !== frame.score.roundNumber) {
      this.index = next;
      this.pending = undefined;
    } else if (next === this.index) {
      this.pending = undefined;
    } else if (next !== this.pending) {
      this.pending = next;
      this.since = now;
    } else if (now - this.since >= (next === null ? 0.8 : 0.3)) {
      this.index = next;
      this.pending = undefined;
    }
    this.lastTime = now;
    this.subject = focus?.id;
    this.round = frame.score.roundNumber;
    return this.index;
  }
}

function clipTracer(t: SandboxTracer, range: FloorRange) {
  const { start, end } = t;
  const lo = Math.min(start.z, end.z), hi = Math.max(start.z, end.z);
  if (hi < range.minZ || lo >= range.maxZ) return null;
  if (lo >= range.minZ && hi < range.maxZ) return t;
  const clip = (p: Vec3) => {
    const z = Math.min(range.maxZ, Math.max(range.minZ, p.z));
    const k = (z - start.z) / (end.z - start.z);
    return { x: start.x + (end.x - start.x) * k, y: start.y + (end.y - start.y) * k, z };
  };
  return { ...t, start: clip(start), end: clip(end) };
}

/** The director and scoreboard keep the complete frame. All tactical passes
 * including halo, bomb, utility glows and smoke shadows see the same slice. */
export function sliceFrame(frame: SandboxFrame, range: FloorRange): SandboxFrame {
  if (range === ALL_HEIGHTS) return frame;
  const inside = (p: Vec3) => p.z >= range.minZ && p.z < range.maxZ;
  return {
    ...frame,
    players: frame.players.filter(p => inside(p.position)),
    grenades: frame.grenades.filter(g => inside(g.position)).map(g => {
      // A grenade can cross a floor twice. Never connect disjoint trail pieces.
      if (!g.trail) return g;
      const lastOutside = g.trail.findLastIndex(p => !inside(p));
      return lastOutside < 0 ? g : { ...g, trail: g.trail.slice(lastOutside + 1) };
    }),
    smokes: frame.smokes.filter(s => inside(s.position)),
    infernos: frame.infernos.map(f => ({ ...f, positions: f.positions.filter(inside) }))
      .filter(f => f.positions.length > 0),
    tracers: frame.tracers.map(t => clipTracer(t, range)).filter(t => t !== null),
    bomb: frame.bomb && inside(frame.bomb.position) ? frame.bomb : null,
  };
}
