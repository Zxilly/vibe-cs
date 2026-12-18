import type { MapSide } from '..';
import type {
  ReplayBulletTrace,
  ReplayDeathEvent,
  ReplayFrameRecord,
  ReplayGrenadeThrowEvent,
  ReplayHeDetonation,
  ReplayHurtEvent,
  ReplayPayload,
  ReplayPlayerRecord,
} from '../../../shared/desktop/dto';
import type { ReplayDynamicProp } from '../../../shared/desktop/generated/ReplayDynamicProp';
import type { AnalysisWorkspace } from '../../../shared/desktop/viewModels';

/** A closed tick interval. Both ends are inclusive, as the wire spells them. */
export interface TickRange {
  readonly startTick: number;
  readonly endTick: number;
}

/**
 * The round the address selects, in ticks. `null` when nothing is selected or
 * the analysis has no such round — both of which mean 「整场」 rather than an
 * error, because the workspace opens with no round chosen.
 */
export function roundBounds(
  analysis: AnalysisWorkspace | undefined,
  round: number | null,
): TickRange | null {
  if (analysis === undefined || round === null) return null;
  const match = analysis.rounds.find((entry) => entry.number === round);
  if (match === undefined) return null;
  if (!Number.isFinite(match.start_tick) || !Number.isFinite(match.end_tick)) return null;
  if (match.end_tick <= match.start_tick) return null;
  return { startTick: match.start_tick, endTick: match.end_tick };
}

export interface ReplaySlice extends TickRange {
  readonly frames: readonly ReplayFrameRecord[];
  readonly bulletTraces: readonly ReplayBulletTrace[];
  readonly dynamicProps: readonly ReplayDynamicProp[];
  readonly heDetonations: readonly ReplayHeDetonation[];
  readonly hurtEvents: readonly ReplayHurtEvent[];
  /** Original death ticks and their packet-space ragdoll evidence, independent of frame interpolation. */
  readonly deathEvents: readonly ReplayDeathEvent[];
  readonly grenadeThrowEvents: readonly ReplayGrenadeThrowEvent[];
  readonly hurtEventsByPlayer: ReadonlyMap<string, readonly ReplayHurtEvent[]>;
  readonly deathEventsByPlayer: ReadonlyMap<string, readonly ReplayDeathEvent[]>;
  readonly grenadeThrowEventsByPlayer: ReadonlyMap<string, readonly ReplayGrenadeThrowEvent[]>;
  /** Ticks per second, from the stream itself rather than from the analysis. */
  readonly tickRate: number;
  /** Frames the whole stream holds, for the provenance line. */
  readonly totalFrames: number;
}

/** Queries sorted event tables at inclusive Demo tick bounds. */
export function replayEventsBetween<T extends { readonly tick: number }>(
  events: readonly T[], startTick: number, endTick: number,
): readonly T[] {
  const boundary = (skip: (tick: number) => boolean) => {
    let low = 0;
    let high = events.length;
    while (low < high) {
      const middle = (low + high) >>> 1;
      if (skip(events[middle]!.tick)) low = middle + 1;
      else high = middle;
    }
    return low;
  };
  return events.slice(boundary((tick) => tick < startTick), boundary((tick) => tick <= endTick));
}

function indexEventsByPlayer<T>(
  events: readonly T[], players: (event: T) => readonly (string | null)[],
): ReadonlyMap<string, readonly T[]> {
  const index = new Map<string, T[]>();
  for (const event of events) {
    for (const id of new Set(players(event))) {
      if (id === null) continue;
      const bucket = index.get(id);
      if (bucket === undefined) index.set(id, [event]);
      else bucket.push(event);
    }
  }
  return index;
}

/**
 * The frames the view is actually going to draw.
 */
export function sliceReplay(
  payload: ReplayPayload | undefined,
  bounds: TickRange | null,
): ReplaySlice | null {
  if (payload === undefined) return null;

  const frames = payload.frames;
  const first = frames[0];
  const last = frames[frames.length - 1];
  const fidelity = payload.fidelity;

  const rawStart = Number.isFinite(fidelity.start_tick) ? fidelity.start_tick : (first?.tick ?? null);
  const rawEnd = Number.isFinite(fidelity.end_tick) ? fidelity.end_tick : (last?.tick ?? null);
  if (rawStart === null || rawEnd === null || rawEnd <= rawStart) return null;

  const startTick = bounds === null ? rawStart : Math.max(rawStart, bounds.startTick);
  const endTick = bounds === null ? rawEnd : Math.min(rawEnd, bounds.endTick);
  if (endTick <= startTick) return null;

  const hurtEvents = replayEventsBetween(payload.hurt_events, startTick, endTick);
  const deathEvents = replayEventsBetween(payload.death_events, startTick, endTick);
  const grenadeThrowEvents = replayEventsBetween(payload.grenade_throw_events, startTick, endTick);
  const combatPlayers = (event: ReplayHurtEvent | ReplayDeathEvent) => [event.victim_player_id, event.attacker_player_id];
  return {
    startTick,
    endTick,
    frames: frames.filter((frame) => frame.tick >= startTick && frame.tick <= endTick),
    heDetonations: payload.he_detonations,
    bulletTraces: payload.bullet_traces,
    dynamicProps: fidelity.dynamic_props ?? [],
    hurtEvents, deathEvents, grenadeThrowEvents,
    hurtEventsByPlayer: indexEventsByPlayer(hurtEvents, combatPlayers),
    deathEventsByPlayer: indexEventsByPlayer(deathEvents, combatPlayers),
    grenadeThrowEventsByPlayer: indexEventsByPlayer(grenadeThrowEvents, (event) => [event.player_id]),
    tickRate: fidelity.tick_rate > 0 ? fidelity.tick_rate : 64,
    totalFrames: frames.length,
  };
}

/** POV and action state from a sampled or presentation player record. */
export function replayPlayerPov(player: ReplayPlayerRecord) {
  const motion = player.motion;
  return {
    aimPunchPitch: motion?.aim_punch_pitch ?? 0,
    aimPunchYaw: motion?.aim_punch_yaw ?? 0,
    viewPunch: motion?.view_punch ?? null,
    flashRemaining: motion?.flash_remaining ?? 0,
    flashMaxAlpha: motion?.flash_max_alpha ?? 0,
    scoped: motion?.scoped ?? false,
    zoomLevel: motion?.zoom_level ?? 0,
    fovOverride: motion?.fov_override ?? null,
    onLadder: motion?.on_ladder ?? false,
    activeWeaponAmmo: motion?.active_weapon_ammo ?? null,
    activeWeaponEntity: motion?.active_weapon_entity ?? null,
    silencerOn: motion?.silencer_on ?? null,
    needsBoltAction: motion?.needs_bolt_action ?? false,
    pinPulled: motion?.pin_pulled ?? false,
    throwStrength: motion?.throw_strength ?? null,
    eyeOffsetZ: motion?.eye_offset_z ?? null,
    leftHanded: motion?.left_handed ?? null,
    viewmodelFov: motion?.viewmodel_fov ?? null,
    viewmodelOffset: motion?.viewmodel_offset ?? null,
    weaponSwitchTick: motion?.weapon_switch_tick ?? null,
  };
}

/** Keeps a playhead inside the slice. Ticks are integers on the wire. */
export function clampTick(tick: number, range: TickRange): number {
  if (!Number.isFinite(tick)) return range.startTick;
  return Math.min(range.endTick, Math.max(range.startTick, tick));
}

/**
 * The index of the last frame at or before `tick`, or `-1` when the playhead
 * sits before the first frame.
 */
export function frameIndexAtTick(frames: readonly { readonly tick: number }[], tick: number): number {
  let low = 0;
  let high = frames.length - 1;
  let found = -1;
  while (low <= high) {
    const middle = (low + high) >> 1;
    const frame = frames[middle];
    if (frame === undefined) break;
    if (frame.tick <= tick) {
      found = middle;
      low = middle + 1;
    } else {
      high = middle - 1;
    }
  }
  return found;
}

export function frameAtTick(
  frames: readonly ReplayFrameRecord[],
  tick: number,
): ReplayFrameRecord | null {
  const index = frameIndexAtTick(frames, tick);
  return index < 0 ? null : (frames[index] ?? null);
}

export function worldPoint(player: ReplayPlayerRecord): { x: number; y: number } | null {
  const [x, y] = player.position;
  if (!Number.isFinite(x) || !Number.isFinite(y)) return null;
  return { x, y };
}

/**
 * `ReplayPlayerRecord.team` is free text — 「CT」/「T」 from the parser, 「A」/「B」
 * from the workspace projection. Only the two side spellings become a `MapSide`.
 */
export function normaliseSide(team: string): MapSide | undefined {
  const key = team.trim().toUpperCase();
  if (key === 'CT') return 'CT';
  if (key === 'T') return 'T';
  return undefined;
}
