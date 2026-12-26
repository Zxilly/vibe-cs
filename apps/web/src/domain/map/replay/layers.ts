import type { EvidenceKind, KillMark } from '../../match';
import { killMarks } from '../../match/killMarks';
import type { Engagement, HeatSample, MapSide, PathSample, PlayerPath } from '..';
import type { MapWorldBounds } from '../mapProjection';
import type {
  HeatPointRecord,
  ReplayFrameRecord,
  ReplayPlayerRecord,
  TimelineEvent,
} from '../../../shared/desktop/dto';
import type { AnalysisWorkspace } from '../../../shared/desktop/viewModels';
import { frameAtTick, frameIndexAtTick, normaliseSide, worldPoint, type ReplaySlice } from './slice';

/* ── tracks ──────────────────────────────────────────────────────────────── */

/** See the module note. Ten tracks of 240 points is the density budget. */
export const PATH_SAMPLE_LIMIT = 240;

/** How many frames are skipped between two kept samples. Never below 1. */
export function pathStride(frameCount: number, limit: number = PATH_SAMPLE_LIMIT): number {
  if (frameCount <= limit || limit < 1) return 1;
  return Math.ceil(frameCount / limit);
}

export interface PlayerTracks {
  readonly paths: readonly PlayerPath[];
  /** 1 when nothing was thinned. Printed by the view when it is not 1. */
  readonly stride: number;
  /** Frames the tracks were built from, before striding. */
  readonly frameCount: number;
}

/**
 * Living positions from round start to the playhead, optionally for one player.
 * Sample only the current round so long demos do not thin out its details.
 */
export function buildPlayerTracks(
  frames: readonly ReplayFrameRecord[],
  upToIndex: number,
  { limit = PATH_SAMPLE_LIMIT, startTick, playerId }: {
    readonly limit?: number;
    readonly startTick?: number | undefined;
    readonly playerId?: string | null | undefined;
  } = {},
): PlayerTracks {
  const last = Math.min(upToIndex, frames.length - 1);
  const first = startTick === undefined ? 0 : frameIndexAtTick(frames, startTick - 1) + 1;
  if (last < first) return { paths: [], stride: 1, frameCount: 0 };

  const frameCount = last - first + 1;
  const stride = pathStride(frameCount, limit);

  const order: string[] = [];
  const samples = new Map<string, PathSample[]>();
  const identity = new Map<string, { name: string; side: MapSide | undefined }>();

  const steps = Math.ceil((last - first) / stride);
  for (let step = 0; step <= steps; step += 1) {
    const frame = frames[Math.min(first + step * stride, last)]!;
    for (const player of frame.players) {
      if (!player.alive || (playerId != null && player.id !== playerId)) continue;
      const point = worldPoint(player);
      if (point === null) continue;
      let track = samples.get(player.id);
      if (track === undefined) {
        track = [];
        samples.set(player.id, track);
        order.push(player.id);
        identity.set(player.id, { name: player.name, side: normaliseSide(player.side ?? player.team) });
      }
      track.push({ ...point, tick: frame.tick });
    }
  }

  const paths: PlayerPath[] = [];
  for (const playerId of order) {
    const track = samples.get(playerId) ?? [];
    const who = identity.get(playerId);
    paths.push({
      playerId,
      playerName: who?.name ?? playerId,
      samples: track,
      ...(who?.side === undefined ? {} : { side: who.side }),
    });
  }

  return { paths, stride, frameCount };
}

/* ── the markers at the playhead ─────────────────────────────────────────── */

export interface PlayerMarker {
  readonly playerId: string;
  readonly playerName: string;
  /** The first character of the name, which is what the artboard prints. */
  readonly initial: string;
  readonly x: number;
  readonly y: number;
  /** World height, only ever compared against another player's. */
  readonly z: number;
  readonly side: MapSide | undefined;
  /** Roster slot, independent of the side after the half-time swap. */
  readonly team: 'A' | 'B';
  readonly health: number;
  readonly weapon: string;
  readonly yaw: number;
}

export function defaultFocusPlayerId(
  slice: ReplaySlice | null,
  roster: readonly { readonly id: string }[],
): string | null {
  if (slice !== null) {
    for (const frame of slice.frames) {
      for (const player of frame.players) {
        if (worldPoint(player) !== null) return player.id;
      }
    }
  }
  return roster[0]?.id ?? null;
}

/** Living players only: a corpse is not a position, and the kill is drawn. */
export function playerMarkers(frame: ReplayFrameRecord | null): readonly PlayerMarker[] {
  if (frame === null) return [];
  const markers: PlayerMarker[] = [];
  for (const player of frame.players) {
    if (!player.alive) continue;
    const point = worldPoint(player);
    if (point === null) continue;
    markers.push({
      playerId: player.id,
      playerName: player.name,
      initial: (player.name.trim()[0] ?? '?').toUpperCase(),
      x: point.x,
      y: point.y,
      z: player.position[2],
      side: normaliseSide(player.side ?? player.team),
      team: player.team === 'A' ? 'A' : 'B',
      health: player.health,
      weapon: player.weapon,
      yaw: player.yaw,
    });
  }
  return markers;
}

/** Half the world width the follow window asks for, in Hammer units. */
export const FOLLOW_HALF_SPAN = 800;

export function playerFocusBounds(frame: ReplayFrameRecord | null, playerId: string | null): MapWorldBounds | null {
  const player = frame?.players.find((entry) => entry.id === playerId);
  const point = player === undefined ? null : worldPoint(player);
  return point === null ? null : {
    minimum: { x: point.x - FOLLOW_HALF_SPAN, y: point.y - FOLLOW_HALF_SPAN },
    maximum: { x: point.x + FOLLOW_HALF_SPAN, y: point.y + FOLLOW_HALF_SPAN },
  };
}

/** More than a jump or a crate apart: another level, not merely uneven ground. */
export const LEVEL_HEIGHT = 128;

export function heightLevel(z: number, referenceZ: number): 'above' | 'below' | null {
  if (Math.abs(z - referenceZ) <= LEVEL_HEIGHT) return null;
  return z > referenceZ ? 'above' : 'below';
}

export type BombPhase = 'planted' | 'defused' | 'exploded';

/** The parser writes exactly these three; `ReplayBomb.state` is typed as text. */
export function bombPhase(state: string): BombPhase {
  return state === 'defused' || state === 'exploded' ? state : 'planted';
}

/* ── duels ───────────────────────────────────────────────────────────────── */

export interface EngagementBuild {
  readonly engagements: readonly Engagement[];
  readonly skipped: number;
}

export function buildEngagements(
  events: readonly RoundEvent[],
  frames: readonly ReplayFrameRecord[],
): EngagementBuild {
  const engagements: Engagement[] = [];
  let skipped = 0;

  for (const event of events) {
    if (event.event.kind !== 'kill') continue;
    const { actor, target } = event.event;
    if (actor === null || target === null) {
      skipped += 1;
      continue;
    }
    const frame = frameAtTick(frames, event.event.tick);
    const attacker = frame === null ? null : findPlayer(frame, actor);
    const victim = frame === null ? null : findPlayer(frame, target);
    if (attacker === null || victim === null) {
      skipped += 1;
      continue;
    }
    const attackerPoint = worldPoint(attacker);
    const victimPoint = worldPoint(victim);
    if (attackerPoint === null || victimPoint === null) {
      skipped += 1;
      continue;
    }

    const attackerSide = normaliseSide(attacker.side ?? attacker.team);
    const victimSide = normaliseSide(victim.side ?? victim.team);

    engagements.push({
      id: event.event.id,
      tick: event.event.tick,
      round: event.round,
      attacker: {
        playerId: attacker.id,
        playerName: attacker.name,
        ...attackerPoint,
        ...(attackerSide === undefined ? {} : { side: attackerSide }),
      },
      victim: {
        playerId: victim.id,
        playerName: victim.name,
        ...victimPoint,
        ...(victimSide === undefined ? {} : { side: victimSide }),
      },
      weapon: event.event.weapon ?? '',
      headshot: event.event.headshot,
      throughWall: event.event.penetrated,
    });
  }

  return { engagements, skipped };
}

function findPlayer(frame: ReplayFrameRecord, who: string): ReplayPlayerRecord | null {
  const key = who.trim();
  if (key === '') return null;
  const byId = frame.players.find((player) => player.id === key);
  if (byId !== undefined) return byId;
  const lowered = key.toLowerCase();
  return frame.players.find((player) => player.name.trim().toLowerCase() === lowered) ?? null;
}

/* ── the event list ──────────────────────────────────────────────────────── */

/** One timeline event with the round it belongs to attached. */
export interface RoundEvent {
  readonly round: number;
  readonly event: TimelineEvent;
}

export function roundEvents(
  analysis: AnalysisWorkspace | undefined,
  round: number | null,
): readonly RoundEvent[] {
  if (analysis === undefined) return [];
  const rows: RoundEvent[] = [];
  for (const entry of analysis.rounds) {
    if (round !== null && entry.number !== round) continue;
    for (const event of entry.events) rows.push({ round: entry.number, event });
  }
  rows.sort((a, b) => a.event.tick - b.event.tick);
  return rows;
}

export const EVENT_EVIDENCE_KIND: Readonly<Record<TimelineEvent['kind'], EvidenceKind | null>> = {
  kill: 'kill',
  damage: null,
  round_start: 'round',
  round_end: 'round',
  bomb_plant: 'objective',
  bomb_defuse: 'objective',
  bomb_explode: 'objective',
  grenade: 'utility',
  purchase: null,
};

/** What artboard 04's right rail lists: kills and objective events. */
export const LISTED_EVIDENCE_KINDS: readonly EvidenceKind[] = ['kill', 'objective'];

export interface ReplayEventRow {
  readonly id: string;
  readonly tick: number;
  readonly round: number;
  readonly kind: EvidenceKind;
  readonly wireKind: TimelineEvent['kind'];
  readonly actor: string | null;
  readonly target: string | null;
  readonly weapon: string | null;
  readonly headshot: boolean;
  readonly penetrated: boolean;
  /** How a kill happened, as the game's notice marks it. */
  readonly marks: readonly KillMark[];
}

/** The listable events of `rows`, in tick order, already narrowed to `kinds`. */
export function replayEventRows(
  rows: readonly RoundEvent[],
  kinds: readonly EvidenceKind[] = LISTED_EVIDENCE_KINDS,
): readonly ReplayEventRow[] {
  const wanted = new Set(kinds);
  const out: ReplayEventRow[] = [];
  for (const { round, event } of rows) {
    const kind = EVENT_EVIDENCE_KIND[event.kind];
    if (kind === null || !wanted.has(kind)) continue;
    out.push({
      id: event.id,
      tick: event.tick,
      round,
      kind,
      wireKind: event.kind,
      actor: event.actor,
      target: event.target,
      weapon: event.weapon,
      headshot: event.headshot,
      penetrated: event.penetrated,
      marks: killMarks(event),
    });
  }
  return out;
}

/** The row the playhead is inside — the last one at or before `tick`. */
export function currentEventId(rows: readonly ReplayEventRow[], tick: number | null): string | null {
  if (tick === null) return null;
  let current: string | null = null;
  for (const row of rows) {
    if (row.tick > tick) break;
    current = row.id;
  }
  return current;
}

/* ── heat ────────────────────────────────────────────────────────────────── */

export function heatSamplesOf(
  points: readonly HeatPointRecord[] | undefined,
  round: number | null,
): readonly HeatSample[] {
  if (points === undefined) return [];
  const samples: HeatSample[] = [];
  for (const point of points) {
    if (round !== null && point.round !== round) continue;
    if (!Number.isFinite(point.x) || !Number.isFinite(point.y)) continue;
    samples.push({
      x: point.x,
      y: point.y,
      weight: Number.isFinite(point.weight) ? point.weight : 1,
      floor: point.floor,
    });
  }
  return samples;
}

export function heatFloors(points: readonly HeatPointRecord[] | undefined): readonly number[] {
  if (points === undefined) return [];
  const floors = new Set<number>();
  for (const point of points) {
    if (Number.isInteger(point.floor)) floors.add(point.floor);
  }
  return [...floors].toSorted((a, b) => a - b);
}
