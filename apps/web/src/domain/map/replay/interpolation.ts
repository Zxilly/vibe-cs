import type {
  ReplayFrameRecord,
  ReplayMotion,
  ReplayPlayerRecord,
  ReplayProjectileRecord,
} from '../../../shared/desktop/dto';
import type { ReplayDynamicProp } from '../../../shared/desktop/generated/ReplayDynamicProp';
import type { ReplayDynamicPropState } from '../../../shared/desktop/generated/ReplayDynamicPropState';
import { frameIndexAtTick } from './slice';

function presentMotion(
  motion: ReplayMotion | undefined, following: ReplayMotion | undefined,
  tick: number, from: number, to: number, tickRate: number, amount: number,
): ReplayMotion | undefined {
  if (motion === undefined || tick === from) return motion;
  const onset = following?.flash_onset_tick;
  const newFlash = following !== undefined && onset != null && onset > from && onset <= tick;
  const flash = newFlash ? following : motion;
  const elapsed = newFlash ? tick - to : Math.max(0, tick - from);
  const flashRemaining = Math.max(0, flash.flash_remaining - elapsed / tickRate);
  const linear = (a: number, b: number) => a + (b - a) * amount;
  const sameWeapon = following !== undefined && motion.active_weapon_entity === following.active_weapon_entity;
  const eye = motion.eye_offset_z;
  const view = motion.view_punch;
  const nextView = following?.view_punch;
  if (following === undefined && flashRemaining === motion.flash_remaining) return motion;
  return {
    ...motion,
    aim_punch_pitch: sameWeapon ? linear(motion.aim_punch_pitch, following.aim_punch_pitch) : motion.aim_punch_pitch,
    aim_punch_yaw: sameWeapon ? linear(motion.aim_punch_yaw, following.aim_punch_yaw) : motion.aim_punch_yaw,
    view_punch: view !== null && nextView != null ? [
      linear(view[0], nextView[0]), linear(view[1], nextView[1]), linear(view[2], nextView[2]),
    ] : view,
    eye_offset_z: eye !== null && following?.eye_offset_z != null ? linear(eye, following.eye_offset_z) : eye,
    flash_remaining: flashRemaining,
    flash_max_alpha: flashRemaining > 0 ? flash.flash_max_alpha : 0,
    flash_onset_tick: flashRemaining > 0 ? flash.flash_onset_tick : null,
  };
}

function interpolateAngle(left: number, right: number, fraction: number): number {
  return left + (((right - left + 180) % 360 + 360) % 360 - 180) * fraction;
}

/** Evaluate a placement from absolute Demo ticks, including backwards seeks. */
export function interpolateDynamicPropState(
  prop: ReplayDynamicProp,
  tick: number,
): Pick<ReplayDynamicPropState, 'intact' | 'angles'> {
  const index = frameIndexAtTick(prop.states, tick);
  const current = prop.states[index];
  if (current === undefined) return { intact: true, angles: prop.spawn_angles };
  const next = prop.states[index + 1];
  if (prop.kind === 'breakable' || !next?.interpolate || tick === current.tick) return current;
  const fraction = (tick - current.tick) / (next.tick - current.tick);
  return {
    intact: true,
    angles: [
      interpolateAngle(current.angles[0], next.angles[0], fraction),
      interpolateAngle(current.angles[1], next.angles[1], fraction),
      interpolateAngle(current.angles[2], next.angles[2], fraction),
    ],
  };
}

const REPLAY_SAMPLE_INTERVAL_TICKS = 8;

function lastRecordWithId<T extends { readonly id: string }>(records: readonly T[], id: string): T | undefined {
  for (let index = records.length - 1; index >= 0; index -= 1) {
    const record = records[index]!;
    if (record.id === id) return record;
  }
  return undefined;
}

function detonationPosition(
  flight: ReplayProjectileRecord, currentTick: number, next: ReplayFrameRecord,
): ReplayProjectileRecord['position'] | undefined {
  if (flight.owner_id === null) return undefined;
  const nextTick = next.tick;
  if (flight.kind === 'he') {
    if (flight.end_tick + 1 !== nextTick) return undefined;
  } else if (flight.kind !== 'flash' || !flight.active || flight.end_tick < currentTick
    || flight.end_tick >= nextTick || nextTick - currentTick > REPLAY_SAMPLE_INTERVAL_TICKS) return undefined;
  const entity = /^projectile:(\d+):\d+$/.exec(flight.id)?.[1];
  if (entity === undefined) return undefined;
  const effectId = `effect:${flight.kind}:id:${entity}:${nextTick}`;
  const effect = lastRecordWithId(next.projectiles, effectId);
  if (effect?.phase === 'effect' && effect.kind === flight.kind && effect.active
    && effect.start_tick === nextTick && effect.owner_id === flight.owner_id) return effect.position;
  return undefined;
}

/** Presentation-only interpolation of position, view angles and crouch amount;
 * discrete health/life/input/look and inferno flames remain at the preceding
 * observed sample. Do not interpolate respawns or teleport gaps. */
export function interpolateReplayFrame(frames: readonly ReplayFrameRecord[], tick: number, tickRate: number): ReplayFrameRecord | null {
  const index = frameIndexAtTick(frames, tick);
  const current = frames[index];
  if (current === undefined) return null;
  const next = frames[index + 1];
  const withDecayedFlash = (player: ReplayPlayerRecord): ReplayPlayerRecord => {
    const motion = presentMotion(player.motion, undefined, tick, current.tick, current.tick, tickRate, 0);
    return motion === undefined || motion === player.motion ? player : { ...player, motion };
  };
  if (next === undefined || next.tick - current.tick > tickRate) {
    const players = tick > current.tick && current.players.some((player) => (player.motion?.flash_remaining ?? 0) > 0)
      ? current.players.map(withDecayedFlash) : current.players;
    return { ...current, tick, players,
      projectiles: current.projectiles.filter((projectile) => tick < projectile.end_tick + 1) };
  }
  const amount = Math.max(0, Math.min(1, (tick - current.tick) / (next.tick - current.tick)));
  const point = (left: readonly number[], right: readonly number[]): [number, number, number] => [
    left[0]! + (right[0]! - left[0]!) * amount,
    left[1]! + (right[1]! - left[1]!) * amount,
    left[2]! + (right[2]! - left[2]!) * amount,
  ];
  const projectiles: ReplayProjectileRecord[] = [];
  for (const projectile of current.projectiles) {
    const observed = tick < projectile.end_tick + 1;
    let destination: ReplayProjectileRecord['position'] | undefined;
    if (projectile.phase === 'flying') {
      const following = lastRecordWithId(next.projectiles, projectile.id);
      if (following?.phase === 'flying') {
        if (observed) destination = following.position;
      } else {
        // An exact adjacent detonation can bridge a flash flight's last sampled tick.
        destination = detonationPosition(projectile, current.tick, next);
      }
    }
    if (destination !== undefined) projectiles.push({ ...projectile, position: point(projectile.position, destination) });
    else if (observed) projectiles.push(projectile);
  }
  return {
    ...current, tick,
    players: current.players.map((player) => {
      const following = lastRecordWithId(next.players, player.id);
      if (following === undefined || !following.alive || !player.alive
        || (player.motion?.pawn_entity != null && following.motion?.pawn_entity != null
          && player.motion.pawn_entity !== following.motion.pawn_entity)) return withDecayedFlash(player);
      const [x, y, z] = player.position;
      const [nextX, nextY, nextZ] = following.position;
      if (Math.hypot(nextX - x, nextY - y, nextZ - z) > 512) return withDecayedFlash(player);
      const motion = presentMotion(player.motion, following.motion, tick, current.tick, next.tick, tickRate, amount);
      return {
        ...player,
        position: point(player.position, following.position),
        yaw: interpolateAngle(player.yaw, following.yaw, amount),
        pitch: interpolateAngle(player.pitch, following.pitch, amount),
        duck: player.duck + (following.duck - player.duck) * amount,
        ...(motion === undefined ? {} : { motion }),
      };
    }),
    projectiles,
  };
}

export interface ProjectileTrail {
  readonly id: string;
  readonly kind: string;
  readonly points: readonly { readonly x: number; readonly y: number; readonly z: number }[];
}

const EMPTY_PROJECTILE_TRAILS: readonly ProjectileTrail[] = [];
const trailWindows = new WeakMap<readonly ReplayFrameRecord[], {
  readonly start: number;
  readonly end: number;
  readonly trails: readonly ProjectileTrail[];
}>();

/** Short, bounded tails over actual observations; reused by replay and preview. */
export function projectileTrails(frames: readonly ReplayFrameRecord[], tick: number, tickRate: number): readonly ProjectileTrail[] {
  const end = frameIndexAtTick(frames, tick);
  const start = Math.max(0, frameIndexAtTick(frames, tick - tickRate * 2));
  const cached = trailWindows.get(frames);
  if (cached?.start === start && cached.end === end) return cached.trails;
  const trails = new Map<string, { id: string; kind: string; points: { x: number; y: number; z: number }[] }>();
  for (let index = start; index <= end; index += 1) {
    for (const projectile of frames[index]?.projectiles ?? []) {
      if (projectile.phase !== 'flying') continue;
      const trail = trails.get(projectile.id) ?? { id: projectile.id, kind: projectile.kind, points: [] };
      trail.points.push({ x: projectile.position[0], y: projectile.position[1], z: projectile.position[2] });
      trails.set(projectile.id, trail);
    }
  }
  const paths = trails.size === 0 ? EMPTY_PROJECTILE_TRAILS : [...trails.values()];
  trailWindows.set(frames, { start, end, trails: paths });
  return paths;
}
