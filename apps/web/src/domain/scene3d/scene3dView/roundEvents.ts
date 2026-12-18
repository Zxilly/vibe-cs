import type {
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
} from '../../../shared/desktop/dto';
import type { TickRange } from '../../map/replayModel';
import type { NativeCombatEvent, NativeSceneFrameSnapshot } from '../nativeScene3d';
import type { PlayerReplayEvents, Scene3DState } from '../types';
import { indexedDeaths, indexedHeDetonations, indexedHurts, indexedImpacts } from './combatEventIndex';
import { partitionPoint } from './tickRange';

export function normalizeBombPhase(state: string): 'planted' | 'exploded' | 'defused' | null {
  const lower = state.toLowerCase();
  if (lower === 'planted' || lower === 'exploded' || lower === 'defused') {
    return lower;
  }
  return null;
}

export function resolveRoundIndex(rounds: readonly TickRange[] | undefined, tick: number): number {
  if (rounds === undefined || rounds.length === 0) return 0;
  for (let i = 0; i < rounds.length; i += 1) {
    const r = rounds[i]!;
    if (tick >= r.startTick && tick <= r.endTick) {
      return i;
    }
  }
  return -1;
}

export interface BreakableTransition {
  readonly tick: number;
  readonly entityIndex: number;
  readonly position: readonly [number, number, number];
}

export function buildBreakableTransitions(
  dynamicProps: Scene3DState['dynamicProps'],
): readonly BreakableTransition[] {
  if (dynamicProps === undefined || dynamicProps.length === 0) return [];
  const transitions: BreakableTransition[] = [];
  for (const prop of dynamicProps) {
    if (prop.kind !== 'breakable') continue;
    for (let i = 1; i < prop.states.length; i += 1) {
      const prev = prop.states[i - 1]!;
      const curr = prop.states[i]!;
      if (prev.intact && !curr.intact) {
        transitions.push({
          tick: curr.tick,
          entityIndex: prop.id,
          position: prop.spawn_origin,
        });
      }
    }
  }
  transitions.sort((a, b) => a.tick - b.tick);
  return transitions;
}

export interface BombTransition {
  readonly tick: number;
  readonly event: 'planted' | 'exploded' | 'defused';
  readonly position: readonly [number, number, number];
}

export function buildBombTransitions(
  frames: readonly ReplayFrameRecord[],
  rounds: readonly TickRange[] | undefined,
): readonly BombTransition[] {
  if (frames.length === 0) return [];
  const transitions: BombTransition[] = [];
  let prevRoundIdx = -2;
  let prevPhase: string | null = null;
  for (const frame of frames) {
    const roundIdx = resolveRoundIndex(rounds, frame.tick);
    if (roundIdx !== prevRoundIdx) {
      prevRoundIdx = roundIdx;
      prevPhase = null;
    }
    const rawState = frame.bomb?.state.toLowerCase() ?? null;
    const phase = frame.bomb !== null ? normalizeBombPhase(frame.bomb.state) : null;
    if (phase !== null && rawState !== prevPhase) {
      transitions.push({
        tick: frame.tick,
        event: phase,
        position: [frame.bomb!.position[0], frame.bomb!.position[1], frame.bomb!.position[2]],
      });
    }
    prevPhase = rawState;
  }
  return transitions;
}

export function latestBombPlantTick(
  transitions: readonly BombTransition[],
  rounds: readonly TickRange[] | undefined,
  tick: number,
): number | null {
  if (transitions.length === 0) return null;
  const roundIdx = resolveRoundIndex(rounds, tick);
  const roundStart =
    rounds !== undefined && rounds.length > 0 && roundIdx >= 0
      ? rounds[roundIdx]!.startTick
      : -Infinity;
  const end = partitionPoint(transitions, (tr) => tr.tick <= tick);
  for (let i = end - 1; i >= 0; i -= 1) {
    const tr = transitions[i]!;
    if (tr.tick < roundStart) break;
    if (tr.event === 'planted') return tr.tick;
  }
  return null;
}

export interface RoundDecalBucket {
  readonly roundKey: number;
  readonly events: readonly NativeCombatEvent[];
}

export interface RoundDecalCursor {
  readonly events: readonly NativeCombatEvent[];
  readonly count: number;
  readonly revision: number;
  readonly stream: object;
  readonly fullPrefix: readonly NativeCombatEvent[];
}

export interface RoundDecalCache {
  cursor?: RoundDecalCursor;
  source?: readonly RoundDecalBucket[];
  roundKey?: number;
  seekRevision?: number;
  lastTick?: number;
}

const EMPTY_EVENTS: readonly NativeCombatEvent[] = [];
const snapshotDecals = new WeakMap<NativeSceneFrameSnapshot, RoundDecalCursor>();

export function attachRoundDecalHistory(
  snapshot: NativeSceneFrameSnapshot, cursor: RoundDecalCursor,
): NativeSceneFrameSnapshot {
  snapshotDecals.set(snapshot, cursor);
  // Direct readers can inspect the full history. IPC prepares this field explicitly.
  Object.defineProperty(snapshot, 'roundDecalEvents', { get: () => cursor.fullPrefix });
  return snapshot;
}

export function roundDecalHistory(snapshot: NativeSceneFrameSnapshot): RoundDecalCursor | undefined {
  return snapshotDecals.get(snapshot);
}

export function buildRoundDecalBuckets(
  rounds: readonly TickRange[] | undefined,
  bulletTraces: readonly ReplayBulletTrace[],
  heDetonations: readonly ReplayHeDetonation[],
  replayEvents: PlayerReplayEvents | undefined,
  bombTransitions: readonly BombTransition[],
  frames: readonly ReplayFrameRecord[] = [],
): readonly RoundDecalBucket[] {
  const bucketCount = rounds !== undefined && rounds.length > 0 ? rounds.length : 1;
  const perRound: NativeCombatEvent[][] = Array.from({ length: bucketCount }, () => []);

  const targetForTick = (evTick: number): NativeCombatEvent[] | null => {
    if (rounds === undefined || rounds.length === 0) return perRound[0]!;
    const idx = resolveRoundIndex(rounds, evTick);
    return idx >= 0 ? (perRound[idx] ?? null) : null;
  };

  for (const impact of indexedImpacts(bulletTraces)) {
    targetForTick(impact.tick)?.push(impact);
  }

  for (const he of indexedHeDetonations(heDetonations)) {
    targetForTick(he.tick)?.push(he);
  }

  for (const hurt of indexedHurts(frames, replayEvents?.hurtEvents)) {
    targetForTick(hurt.tick)?.push(hurt);
  }
  for (const death of indexedDeaths(replayEvents?.deathEvents)) {
    targetForTick(death.tick)?.push(death);
  }

  for (const bt of bombTransitions) {
    if (bt.event !== 'exploded') continue;
    const list = targetForTick(bt.tick);
    if (list !== null) {
      list.push({
        kind: 'bomb',
        tick: bt.tick,
        event: bt.event,
        position: bt.position,
      });
    }
  }

  // Record molotov/incendiary flame cells into round decal buckets (`08e0becc:worldDecals.ts::infernoFootprints`)
  // so seek/rebuild preserves extinguished molotov burns during their 34s fade window.
  const infernoSites = new Map<
    string,
    {
      endTick: number;
      grenade: string;
      cells: Map<string, { tick: number; position: readonly [number, number, number] }>;
    }
  >();
  for (const frame of frames) {
    for (const proj of frame.projectiles) {
      if (proj.phase !== 'effect') continue;
      const lower = proj.kind.toLowerCase();
      if (!lower.includes('molotov') && !lower.includes('incendiary') && !lower.includes('inferno')) {
        continue;
      }
      const siteId = proj.id || `${frame.tick}:${Math.round(proj.position[0])}`;
      let site = infernoSites.get(siteId);
      if (site === undefined) {
        site = {
          endTick: proj.end_tick ?? frame.tick,
          grenade: lower.includes('incendiary') ? 'incendiary' : 'molotov',
          cells: new Map(),
        };
        infernoSites.set(siteId, site);
      }
      if (proj.end_tick !== undefined) {
        site.endTick = Math.max(site.endTick, proj.end_tick);
      } else {
        site.endTick = Math.max(site.endTick, frame.tick);
      }
      const flameList =
        proj.flames !== undefined && proj.flames.length > 0 ? proj.flames : [proj.position];
      for (const flame of flameList) {
        const cellKey = `${Math.round(flame[0] / 15)},${Math.round(flame[1] / 15)},${Math.round(flame[2] / 15)}`;
        if (!site.cells.has(cellKey)) {
          site.cells.set(cellKey, {
            tick: frame.tick,
            position: [flame[0], flame[1], flame[2]],
          });
        }
      }
    }
  }
  for (const site of infernoSites.values()) {
    const extTick = site.endTick + 1;
    for (const cell of site.cells.values()) {
      const list = targetForTick(cell.tick);
      if (list !== null) {
        list.push({
          kind: 'grenadeDetonate',
          tick: cell.tick,
          grenade: site.grenade,
          position: cell.position,
          extinguishedTick: extTick,
        });
      }
    }
  }

  return perRound.map((events, roundKey) => {
    events.sort((a, b) => a.tick - b.tick);
    return { roundKey, events };
  });
}

export function queryRoundDecalHistory(
  buckets: readonly RoundDecalBucket[],
  roundIndex: number,
  tick: number,
  cache: RoundDecalCache,
  seekRevision: number,
): RoundDecalCursor {
  const bucket = buckets[roundIndex];
  const roundKey = bucket?.roundKey ?? -1;
  const events = bucket?.events ?? EMPTY_EVENTS;
  const count = partitionPoint(events, (event) => event.tick <= tick);
  const previous = cache.cursor;
  const sameStream = previous !== undefined && cache.source === buckets && cache.roundKey === roundKey
    && cache.seekRevision === seekRevision && tick >= (cache.lastTick ?? tick);
  cache.lastTick = tick;

  if (sameStream && previous.count === count) return previous;

  let prefix: readonly NativeCombatEvent[] | undefined;
  const cursor: RoundDecalCursor = {
    events,
    count,
    revision: (previous?.revision ?? 0) + 1,
    stream: sameStream ? previous.stream : {},
    get fullPrefix() {
      return prefix ??= count === 0 ? EMPTY_EVENTS : count === events.length ? events : events.slice(0, count);
    },
  };
  cache.source = buckets;
  cache.roundKey = roundKey;
  cache.seekRevision = seekRevision;
  cache.cursor = cursor;
  return cursor;
}
