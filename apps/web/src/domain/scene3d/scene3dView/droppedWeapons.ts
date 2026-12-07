import type { ReplayFrameRecord } from '../../../shared/desktop/dto';
import type { ReplayDeathEvent } from '../../../shared/desktop/generated/ReplayDeathEvent';
import { frameIndexAtTick, type TickRange } from '../../map/replayModel';
import type { NativeDroppedWeapon, NativePaintState } from '../nativeScene3d';
import type { PlayerReplayEvents } from '../types';
import { decodeInventoryItemCosmetics, isDeathEvent } from './replayCosmetics';
import { resolveRoundIndex } from './roundEvents';

const DEATH_GRIP_RELEASE_SECONDS = 0.04;

// CS2 primary, pistol, and Zeus econ item defs matching `968dc392:worldDynamics.ts::DROP_ITEMS`.
const DROP_ITEMS: ReadonlySet<number> = new Set([
  1, 2, 3, 4, 7, 8, 9, 10, 11, 13, 14, 16, 17, 19, 23, 24, 25, 26, 27, 28, 29,
  30, 31, 32, 33, 34, 35, 36, 38, 39, 40, 60, 61, 63, 64,
]);

const DROP_PICKUP_DISTANCE = 72;
const DROP_FLOOR_OFFSET = 1.25;
const DROP_CONTINUOUS_OBS_MAX_SEC = 0.5;
const DROP_WEAR_TOLERANCE = 0.001;

const EMPTY_DROPS: readonly NativeDroppedWeapon[] = [];

interface DropChangePoint {
  readonly tick: number;
  readonly weapons: readonly NativeDroppedWeapon[];
}

export interface RoundDropSchedule {
  readonly startTick: number;
  readonly endTick: number;
  readonly changes: readonly DropChangePoint[];
}

type ReplayPlayerRecord = ReplayFrameRecord['players'][number];

interface PendingDropRecord {
  readonly tick: number;
  readonly releaseTick: number;
  readonly holder: string;
  readonly entity: number | null;
  readonly weapon: NativeDroppedWeapon;
}

interface PlayerDropObservation {
  readonly tick: number;
  readonly player: ReplayPlayerRecord;
}

function seedOf(text: string): number {
  let hash = 2166136261;
  for (let i = 0; i < text.length; i += 1) {
    hash = Math.imul(hash ^ text.charCodeAt(i), 16777619);
  }
  return (hash >>> 0) / 4294967296;
}

function deathGripReleaseTick(deathTick: number, tickRate: number): number {
  return deathTick + DEATH_GRIP_RELEASE_SECONDS * tickRate;
}

function sameNativePaint(
  a: NativePaintState | null | undefined,
  b: NativePaintState | null | undefined,
): boolean {
  if ((a ?? null) === (b ?? null)) return true;
  if (a == null || b == null) return false;
  return a.kit === b.kit && a.seed === b.seed && Math.abs(a.wear - b.wear) < DROP_WEAR_TOLERANCE;
}

function collectDropPickups(
  active: PendingDropRecord[],
  player: ReplayPlayerRecord,
  before: PlayerDropObservation,
  tick: number,
): boolean {
  const entity = player.motion?.active_weapon_entity ?? null;
  const exact = entity === null
    ? -1
    : active.findIndex(
      (drop) =>
        drop.entity === entity
        && drop.weapon.itemDef === player.weapon_item
        && drop.holder !== player.id
        && tick > drop.tick,
    );
  if (exact >= 0) active.splice(exact, 1);
  let picked = exact >= 0;

  const previousItems = before.player.inventory?.weapons;
  const currentItems = player.inventory?.weapons;
  if (previousItems === undefined || currentItems === undefined) return picked;

  for (const acquired of currentItems) {
    if ((exact >= 0 && acquired.active) || previousItems.some((entry) => entry.item === acquired.item)) {
      continue;
    }
    const paint: NativePaintState | null = acquired.active
      ? (player.weapon_paint !== null
        ? { kit: player.weapon_paint.kit, seed: player.weapon_paint.seed, wear: player.weapon_paint.wear }
        : null)
      : decodeInventoryItemCosmetics(acquired).paint;
    let nearest = DROP_PICKUP_DISTANCE;
    let inferred = -1;
    for (let i = 0; i < active.length; i += 1) {
      const drop = active[i]!;
      if (
        drop.holder === player.id
        || tick <= drop.tick
        || acquired.item !== drop.weapon.itemDef
        || (acquired.active && entity !== null && drop.entity !== null)
        || !sameNativePaint(paint, drop.weapon.paint)
      ) {
        continue;
      }
      const [x, y, z] = drop.weapon.position;
      const distance = Math.hypot(player.position[0] - x, player.position[1] - y, player.position[2] - z);
      if (distance <= nearest) {
        nearest = distance;
        inferred = i;
      }
    }
    if (inferred !== -1) {
      active.splice(inferred, 1);
      picked = true;
    }
  }
  return picked;
}

function placeDroppedWeaponRecord(
  player: ReplayPlayerRecord,
  tick: number,
  tickRate: number,
): PendingDropRecord | null {
  const item = player.weapon_item;
  if (item === null || !DROP_ITEMS.has(item)) return null;
  if (player.motion?.airborne === true) return null;
  const releaseTick = deathGripReleaseTick(tick, tickRate);
  const id = `drop:${tick}:${player.id}:${item}`;
  const yaw = seedOf(id) * 360;
  const paint: NativePaintState | null = player.weapon_paint !== null
    ? { kit: player.weapon_paint.kit, seed: player.weapon_paint.seed, wear: player.weapon_paint.wear }
    : null;
  return {
    tick,
    releaseTick,
    holder: player.id,
    entity: player.motion?.active_weapon_entity ?? null,
    weapon: {
      id,
      itemDef: item,
      weapon: player.weapon || null,
      position: [player.position[0], player.position[1], player.position[2] + DROP_FLOOR_OFFSET],
      angles: [0, yaw, 0],
      paint,
    },
  };
}

function buildRoundDropSchedule(
  frames: readonly ReplayFrameRecord[],
  deaths: readonly ReplayDeathEvent[],
  startTick: number,
  endTick: number,
  tickRate: number,
): RoundDropSchedule {
  const previous = new Map<string, PlayerDropObservation>();
  const lastAlive = new Map<string, PlayerDropObservation>();
  const active: PendingDropRecord[] = [];
  const changes: DropChangePoint[] = [];

  let frameIndex = Math.max(0, frameIndexAtTick(frames, startTick - 1) + 1);
  let deathIndex = Math.max(0, frameIndexAtTick(deaths, startTick - 1) + 1);
  let releaseIndex = deathIndex;
  let visible: readonly NativeDroppedWeapon[] = EMPTY_DROPS;

  while (frameIndex < frames.length || deathIndex < deaths.length || releaseIndex < deaths.length) {
    const frame = frames[frameIndex];
    const death = deaths[deathIndex];
    const releaseDeath = deaths[releaseIndex];
    const releaseTick = releaseDeath !== undefined ? deathGripReleaseTick(releaseDeath.tick, tickRate) : Infinity;
    const tick = Math.min(frame?.tick ?? Infinity, death?.tick ?? Infinity, releaseTick);
    if (!Number.isFinite(tick) || tick > endTick) break;

    let changed = false;
    if (frame?.tick === tick) {
      frameIndex += 1;
      for (const player of frame.players) {
        const before = previous.get(player.id);
        const observation: PlayerDropObservation = { tick, player };
        previous.set(player.id, observation);
        if (!player.alive) continue;
        lastAlive.set(player.id, observation);
        if (
          before !== undefined
          && before.player.alive
          && tick - before.tick <= tickRate * DROP_CONTINUOUS_OBS_MAX_SEC
          && before.player.motion?.pawn_entity === player.motion?.pawn_entity
        ) {
          changed = collectDropPickups(active, player, before, tick) || changed;
        }
      }
    }

    while (deathIndex < deaths.length && deaths[deathIndex]!.tick === tick) {
      const currentDeath = deaths[deathIndex]!;
      deathIndex += 1;
      const victim = lastAlive.get(currentDeath.victim_player_id);
      if (victim === undefined) continue;
      lastAlive.delete(currentDeath.victim_player_id);
      const drop = tick - victim.tick <= tickRate ? placeDroppedWeaponRecord(victim.player, tick, tickRate) : null;
      if (drop !== null) active.push(drop);
    }

    if (tick === releaseTick) {
      do {
        releaseIndex += 1;
      } while (
        releaseIndex < deaths.length
        && deathGripReleaseTick(deaths[releaseIndex]!.tick, tickRate) === tick
      );
    }

    if (changed || tick === releaseTick) {
      const weapons = active.filter((drop) => drop.releaseTick <= tick).map((drop) => drop.weapon);
      if (weapons.length === visible.length && weapons.every((w, i) => w === visible[i])) continue;
      visible = weapons;
      changes.push({ tick, weapons });
    }
  }

  return { startTick, endTick, changes };
}

export function buildDroppedWeaponSchedules(
  frames: readonly ReplayFrameRecord[],
  replayEvents: PlayerReplayEvents | undefined,
  rounds: readonly TickRange[] | undefined,
  tickRate: number,
): readonly RoundDropSchedule[] {
  if (frames.length === 0) return [];
  const safeRate = Math.max(1, tickRate);
  const deaths: ReplayDeathEvent[] = [];
  if (replayEvents?.deathEvents !== undefined) {
    for (const raw of replayEvents.deathEvents) {
      if (isDeathEvent(raw)) deaths.push(raw);
    }
    deaths.sort((a, b) => a.tick - b.tick);
  }
  if (deaths.length === 0) return [];

  if (rounds !== undefined && rounds.length > 0) {
    return rounds.map((r) => buildRoundDropSchedule(frames, deaths, r.startTick, r.endTick, safeRate));
  }
  const firstTick = frames[0]!.tick;
  const lastTick = frames[frames.length - 1]!.tick;
  return [buildRoundDropSchedule(frames, deaths, firstTick, lastTick, safeRate)];
}

export function droppedWeaponsAtTick(
  schedules: readonly RoundDropSchedule[],
  rounds: readonly TickRange[] | undefined,
  tick: number,
): readonly NativeDroppedWeapon[] {
  if (schedules.length === 0) return EMPTY_DROPS;
  const roundIdx = resolveRoundIndex(rounds, tick);
  const schedule = roundIdx >= 0 ? schedules[roundIdx] : undefined;
  if (schedule === undefined || tick < schedule.startTick || tick > schedule.endTick) {
    return EMPTY_DROPS;
  }
  const idx = frameIndexAtTick(schedule.changes, tick);
  return idx >= 0 ? (schedule.changes[idx]?.weapons ?? EMPTY_DROPS) : EMPTY_DROPS;
}
