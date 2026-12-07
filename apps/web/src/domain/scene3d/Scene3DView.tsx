import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type WheelEvent as ReactWheelEvent,
} from 'react';

import { Button, Checkbox, NativeSelect, cn } from '../../design/primitives';
import type {
  CameraPoseDiagnostic,
  CameraSample,
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
} from '../../shared/desktop/dto';
import type { ReplayDeathEvent } from '../../shared/desktop/generated/ReplayDeathEvent';
import type { ReplayHurtEvent } from '../../shared/desktop/generated/ReplayHurtEvent';
import type { ReplayInventoryItem } from '../../shared/desktop/generated/ReplayInventoryItem';
import type { ReplaySmokeKeyframe } from '../../shared/desktop/generated/ReplaySmokeKeyframe';
import { frameIndexAtTick, interpolateDynamicPropState, type TickRange } from '../map/replayModel';
import {
  getNativeScene3DApi,
  type NativeBombState,
  type NativeCameraSample,
  type NativeCharmState,
  type NativeCombatEvent,
  type NativeDroppedWeapon,
  type NativeFlashMode,
  type NativeGloveState,
  type NativeInventoryWeapon,
  type NativePaintState,
  type NativePlayerState,
  type NativePropState,
  type NativeRendererInfo,
  type NativeSceneFrameSnapshot,
  type NativeStickerState,
  type NativeTracerState,
  type NativeUtilityState,
} from './nativeScene3d';
import { Scene3DQualityPopover } from './Scene3DQualityPopover';
import { toNativeRenderQuality, useScene3DQuality } from './scene3dQuality';
import type { PlayerReplayEvents, Scene3DMode, Scene3DState } from './types';

const SCENE3D_MODES = {
  free: 'free',
  follow: 'follow',
  camera: 'camera',
} as const satisfies Record<Scene3DMode, Scene3DMode>;

const ARROW_PAN_DELTA: Readonly<Record<string, readonly [number, number]>> = {
  ArrowLeft: [48, 0],
  ArrowRight: [-48, 0],
  ArrowUp: [0, 48],
  ArrowDown: [0, -48],
};

const FLY_KEYS = new Set(['KeyW', 'KeyA', 'KeyS', 'KeyD', 'KeyQ', 'KeyE']);

let nextViewportSeq = 0;

function allocateViewportId(): string {
  nextViewportSeq += 1;
  return `vp-${nextViewportSeq}`;
}

function isScene3DMode(value: string): value is Scene3DMode {
  return value === SCENE3D_MODES.free || value === SCENE3D_MODES.follow || value === SCENE3D_MODES.camera;
}

function lerpAngleDeg(a: number, b: number, alpha: number): number {
  let delta = ((b - a + 540) % 360) - 180;
  if (delta < -180) delta += 360;
  return a + delta * alpha;
}

function slerpQuaternion(
  a: readonly [number, number, number, number],
  b: readonly [number, number, number, number],
  alpha: number,
): [number, number, number, number] {
  let bx = b[0];
  let by = b[1];
  let bz = b[2];
  let bw = b[3];
  let dot = a[0] * bx + a[1] * by + a[2] * bz + a[3] * bw;
  if (dot < 0) {
    dot = -dot;
    bx = -bx;
    by = -by;
    bz = -bz;
    bw = -bw;
  }
  let x: number;
  let y: number;
  let z: number;
  let w: number;
  if (dot > 0.9995) {
    x = a[0] + (bx - a[0]) * alpha;
    y = a[1] + (by - a[1]) * alpha;
    z = a[2] + (bz - a[2]) * alpha;
    w = a[3] + (bw - a[3]) * alpha;
  } else {
    const theta0 = Math.acos(Math.min(1, Math.max(-1, dot)));
    const sinTheta0 = Math.sin(theta0);
    const theta = theta0 * alpha;
    const sinTheta = Math.sin(theta);
    const s0 = Math.cos(theta) - (dot * sinTheta) / sinTheta0;
    const s1 = sinTheta / sinTheta0;
    x = a[0] * s0 + bx * s1;
    y = a[1] * s0 + by * s1;
    z = a[2] * s0 + bz * s1;
    w = a[3] * s0 + bw * s1;
  }
  const len = Math.hypot(x, y, z, w) || 1;
  return [x / len, y / len, z / len, w / len];
}

function quaternionToSourceYawPitch(q: readonly [number, number, number, number]): { yaw: number; pitch: number } {
  const [x, y, z, w] = q;
  // Forward vector (+X in Source) rotated by unit quaternion q.
  const fx = 1 - 2 * (y * y + z * z);
  const fy = 2 * (x * y + w * z);
  const fz = 2 * (x * z - w * y);
  const yaw = (Math.atan2(fy, fx) * 180) / Math.PI;
  const pitch = (-Math.asin(Math.max(-1, Math.min(1, fz))) * 180) / Math.PI;
  return { yaw, pitch };
}

function cameraPoseHasIssue(pose: CameraPoseDiagnostic | undefined): boolean {
  return (
    pose !== undefined
    && (pose.insideSolid
      || pose.nearWall
      || pose.crossedSurface
      || pose.headOccluded === true
      || pose.chestOccluded === true
      || pose.targetInView === false)
  );
}

function buildCameraPathSamples(
  samples: readonly CameraSample[] | null,
  diagnostics: readonly CameraPoseDiagnostic[] | null,
): readonly NativeCameraSample[] {
  if (samples === null || samples.length === 0) return [];
  return samples.map((s, index) => {
    const { yaw, pitch } = quaternionToSourceYawPitch(s.quaternion);
    return {
      tick: s.tick,
      position: [s.position.x, s.position.y, s.position.z],
      quaternion: [s.quaternion[0], s.quaternion[1], s.quaternion[2], s.quaternion[3]],
      yaw,
      pitch,
      fov: s.fov,
      hasIssue: cameraPoseHasIssue(diagnostics?.[index]),
    };
  });
}

function sampleCameraAtTick(
  samples: readonly CameraSample[] | null,
  diagnostics: readonly CameraPoseDiagnostic[] | null,
  tick: number,
): NativeCameraSample | null {
  if (samples === null || samples.length === 0) return null;
  if (tick <= samples[0]!.tick) {
    const s = samples[0]!;
    const { yaw, pitch } = quaternionToSourceYawPitch(s.quaternion);
    return {
      tick: s.tick,
      position: [s.position.x, s.position.y, s.position.z],
      quaternion: [s.quaternion[0], s.quaternion[1], s.quaternion[2], s.quaternion[3]],
      yaw,
      pitch,
      fov: s.fov,
      hasIssue: cameraPoseHasIssue(diagnostics?.[0]),
    };
  }
  const lastIdx = samples.length - 1;
  const last = samples[lastIdx]!;
  if (tick >= last.tick) {
    const { yaw, pitch } = quaternionToSourceYawPitch(last.quaternion);
    return {
      tick: last.tick,
      position: [last.position.x, last.position.y, last.position.z],
      quaternion: [last.quaternion[0], last.quaternion[1], last.quaternion[2], last.quaternion[3]],
      yaw,
      pitch,
      fov: last.fov,
      hasIssue: cameraPoseHasIssue(diagnostics?.[lastIdx]),
    };
  }
  let lo = 0;
  let hi = lastIdx;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (samples[mid]!.tick <= tick) lo = mid;
    else hi = mid;
  }
  const a = samples[lo]!;
  const b = samples[hi]!;
  const span = Math.max(1e-6, b.tick - a.tick);
  const alpha = Math.max(0, Math.min(1, (tick - a.tick) / span));
  const quat = slerpQuaternion(a.quaternion, b.quaternion, alpha);
  const { yaw, pitch } = quaternionToSourceYawPitch(quat);
  const nearestIdx = alpha < 0.5 ? lo : hi;
  return {
    tick,
    position: [
      a.position.x + (b.position.x - a.position.x) * alpha,
      a.position.y + (b.position.y - a.position.y) * alpha,
      a.position.z + (b.position.z - a.position.z) * alpha,
    ],
    quaternion: quat,
    yaw,
    pitch,
    fov: a.fov + (b.fov - a.fov) * alpha,
    hasIssue: cameraPoseHasIssue(diagnostics?.[nearestIdx]),
  };
}

const attrU32Scratch = new Uint32Array(1);
const attrF32Scratch = new Float32Array(attrU32Scratch.buffer);

function rawU32ToF32(raw: number): number {
  attrU32Scratch[0] = raw >>> 0;
  return attrF32Scratch[0] ?? 0;
}

interface DecodedItemCosmetics {
  readonly paint: NativePaintState | null;
  readonly stickers: readonly NativeStickerState[];
  readonly stattrak: number | null;
  readonly charm: NativeCharmState | null;
}

function decodeInventoryItemCosmetics(item: ReplayInventoryItem): DecodedItemCosmetics {
  let paintKit: number | null = null;
  let paintSeed = 0;
  let paintWear = 0;
  let stattrak: number | null = null;
  const stickerMap = new Map<number, {
    stickerId: number;
    wear: number;
    scale: number;
    rotation: number;
    offsetX: number;
    offsetY: number;
  }>();
  let charmId: number | null = null;
  let charmSeed = 0;
  let charmOx: number | null = null;
  let charmOy: number | null = null;
  let charmOz: number | null = null;

  const ensureSticker = (slot: number) => {
    let entry = stickerMap.get(slot);
    if (entry === undefined) {
      entry = { stickerId: 0, wear: 0, scale: 1, rotation: 0, offsetX: 0, offsetY: 0 };
      stickerMap.set(slot, entry);
    }
    return entry;
  };

  for (const [defIdx, raw] of item.attributes) {
    if (defIdx === 6) {
      const f = rawU32ToF32(raw);
      paintKit = Number.isFinite(f) && f > 0 && f < 100_000 ? Math.round(f) : raw;
    } else if (defIdx === 7) {
      const f = rawU32ToF32(raw);
      paintSeed = Number.isFinite(f) && f >= 0 && f <= 10_000 ? Math.round(f) : raw;
    } else if (defIdx === 8) {
      const f = rawU32ToF32(raw);
      paintWear = Number.isFinite(f) ? Math.max(0, Math.min(1, f)) : 0;
    } else if (defIdx === 80) {
      stattrak = raw >>> 0;
    } else if (defIdx >= 113 && defIdx <= 132) {
      const slot = Math.floor((defIdx - 113) / 4);
      const sub = (defIdx - 113) % 4;
      const st = ensureSticker(slot);
      if (sub === 0) st.stickerId = raw >>> 0;
      else if (sub === 1) st.wear = rawU32ToF32(raw);
      else if (sub === 2) st.scale = rawU32ToF32(raw);
      else st.rotation = rawU32ToF32(raw);
    } else if (defIdx >= 278 && defIdx <= 287) {
      const slot = Math.floor((defIdx - 278) / 2);
      const st = ensureSticker(slot);
      if ((defIdx - 278) % 2 === 0) st.offsetX = rawU32ToF32(raw);
      else st.offsetY = rawU32ToF32(raw);
    } else if (defIdx === 299) {
      charmId = raw >>> 0;
    } else if (defIdx === 300) {
      charmOx = rawU32ToF32(raw);
    } else if (defIdx === 301) {
      charmOy = rawU32ToF32(raw);
    } else if (defIdx === 302) {
      charmOz = rawU32ToF32(raw);
    } else if (defIdx === 306) {
      charmSeed = raw >>> 0;
    }
  }

  const stickers: NativeStickerState[] = [];
  for (const [slot, st] of stickerMap) {
    if (st.stickerId > 0) {
      stickers.push({
        slot,
        stickerId: st.stickerId,
        wear: st.wear,
        scale: st.scale > 0 ? st.scale : 1,
        rotation: st.rotation,
        offsetX: st.offsetX,
        offsetY: st.offsetY,
      });
    }
  }
  stickers.sort((a, b) => a.slot - b.slot);

  const paint: NativePaintState | null =
    paintKit !== null && paintKit > 0 ? { kit: paintKit, seed: paintSeed, wear: paintWear } : null;
  const charm: NativeCharmState | null =
    charmId !== null && charmId > 0
      ? {
        charmId,
        seed: charmSeed,
        offset:
          charmOx !== null && charmOy !== null && charmOz !== null
            ? [charmOx, charmOy, charmOz]
            : null,
      }
      : null;

  return { paint, stickers, stattrak, charm };
}

function toByteArray(cells: Uint8Array | number[]): readonly number[] {
  return Array.isArray(cells) ? cells : Array.from(cells);
}

function sampleSmokeKeyframes(
  keyframes: readonly ReplaySmokeKeyframe[] | undefined,
  tick: number,
): {
  readonly smokeField: readonly number[] | null;
  readonly prevSmokeField: readonly number[] | null;
  readonly smokeFieldMix: number;
} {
  if (keyframes === undefined || keyframes.length === 0) {
    return { smokeField: null, prevSmokeField: null, smokeFieldMix: 1 };
  }
  let currIdx = 0;
  for (let i = 0; i < keyframes.length; i += 1) {
    if (keyframes[i]!.tick <= tick) currIdx = i;
    else break;
  }
  const curr = keyframes[currIdx]!;
  if (currIdx === 0) {
    return { smokeField: toByteArray(curr.cells), prevSmokeField: null, smokeFieldMix: 1 };
  }
  const prev = keyframes[currIdx - 1]!;
  const span = Math.max(1e-4, curr.tick - prev.tick);
  const mix = Math.max(0, Math.min(1, (tick - prev.tick) / span));
  return {
    smokeField: toByteArray(curr.cells),
    prevSmokeField: toByteArray(prev.cells),
    smokeFieldMix: mix,
  };
}

function isHurtEvent(v: unknown): v is ReplayHurtEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'damage' in v && 'tick' in v;
}

function isDeathEvent(v: unknown): v is ReplayDeathEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'headshot' in v && 'tick' in v && !('damage' in v);
}

const DEFAULT_FLASH_MODE: NativeFlashMode = 'observer';
const C4_TIMER_SECONDS = 40;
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

function normalizeBombPhase(state: string): 'planted' | 'exploded' | 'defused' | null {
  const lower = state.toLowerCase();
  if (lower === 'planted' || lower === 'exploded' || lower === 'defused') {
    return lower;
  }
  return null;
}

function resolveRoundIndex(rounds: readonly TickRange[] | undefined, tick: number): number {
  if (rounds === undefined || rounds.length === 0) return 0;
  for (let i = 0; i < rounds.length; i += 1) {
    const r = rounds[i]!;
    if (tick >= r.startTick && tick <= r.endTick) {
      return i;
    }
  }
  return -1;
}

function resolveRoundNumber(rounds: readonly TickRange[] | undefined, tick: number): number | null {
  if (rounds === undefined || rounds.length === 0) return null;
  const idx = resolveRoundIndex(rounds, tick);
  return idx >= 0 ? idx + 1 : null;
}

interface DropChangePoint {
  readonly tick: number;
  readonly weapons: readonly NativeDroppedWeapon[];
}

interface RoundDropSchedule {
  readonly startTick: number;
  readonly endTick: number;
  readonly changes: readonly DropChangePoint[];
}

const EMPTY_DROPS: readonly NativeDroppedWeapon[] = [];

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

function sameNativePaint(a: NativePaintState | null | undefined, b: NativePaintState | null | undefined): boolean {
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

function buildDroppedWeaponSchedules(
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

function droppedWeaponsAtTick(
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

interface BreakableTransition {
  readonly tick: number;
  readonly entityIndex: number;
  readonly position: readonly [number, number, number];
}

function buildBreakableTransitions(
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

interface BombTransition {
  readonly tick: number;
  readonly event: 'planted' | 'exploded' | 'defused';
  readonly position: readonly [number, number, number];
}

function buildBombTransitions(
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

function latestBombPlantTick(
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
  for (let i = transitions.length - 1; i >= 0; i -= 1) {
    const tr = transitions[i]!;
    if (tr.tick > tick) continue;
    if (tr.tick < roundStart) break;
    if (tr.event === 'planted') return tr.tick;
  }
  return null;
}

interface RoundDecalBucket {
  readonly roundKey: number;
  readonly events: readonly NativeCombatEvent[];
}

interface RoundDecalCache {
  roundKey: number;
  count: number;
  revision: number;
  events: readonly NativeCombatEvent[];
  source: readonly RoundDecalBucket[] | null;
}

const EMPTY_EVENTS: readonly NativeCombatEvent[] = [];

function buildRoundDecalBuckets(
  rounds: readonly TickRange[] | undefined,
  bulletTraces: readonly ReplayBulletTrace[],
  heDetonations: readonly ReplayHeDetonation[],
  replayEvents: PlayerReplayEvents | undefined,
  bombTransitions: readonly BombTransition[],
): readonly RoundDecalBucket[] {
  const bucketCount = rounds !== undefined && rounds.length > 0 ? rounds.length : 1;
  const perRound: NativeCombatEvent[][] = Array.from({ length: bucketCount }, () => []);

  const targetForTick = (evTick: number): NativeCombatEvent[] | null => {
    if (rounds === undefined || rounds.length === 0) return perRound[0]!;
    const idx = resolveRoundIndex(rounds, evTick);
    return idx >= 0 ? (perRound[idx] ?? null) : null;
  };

  for (const tr of bulletTraces) {
    const list = targetForTick(tr.tick);
    if (list !== null) {
      list.push({
        kind: 'impact',
        tick: tr.tick,
        start: [tr.start[0], tr.start[1], tr.start[2]],
        end: [tr.end[0], tr.end[1], tr.end[2]],
      });
    }
  }

  for (const he of heDetonations) {
    const list = targetForTick(he.tick);
    if (list !== null) {
      list.push({
        kind: 'grenadeDetonate',
        tick: he.tick,
        grenade: 'hegrenade',
        position: [he.position[0], he.position[1], he.position[2]],
      });
    }
  }

  if (replayEvents?.hurtEvents !== undefined) {
    for (const raw of replayEvents.hurtEvents) {
      if (!isHurtEvent(raw)) continue;
      const list = targetForTick(raw.tick);
      if (list !== null) {
        list.push({
          kind: 'hurt',
          tick: raw.tick,
          victimId: raw.victim_player_id,
          attackerId: raw.attacker_player_id,
          damage: raw.damage,
          hitgroup: raw.hitgroup,
          headshot: raw.headshot,
          armorDamage: raw.armor_damage,
        });
      }
    }
  }

  if (replayEvents?.deathEvents !== undefined) {
    for (const raw of replayEvents.deathEvents) {
      if (!isDeathEvent(raw)) continue;
      const list = targetForTick(raw.tick);
      if (list !== null) {
        const rag = raw.ragdoll ?? null;
        list.push({
          kind: 'kill',
          tick: raw.tick,
          victimId: raw.victim_player_id,
          attackerId: raw.attacker_player_id,
          headshot: raw.headshot,
          hitgroup: raw.hitgroup,
          victimPosition: rag?.victim_position ?? null,
          attackerPosition: rag?.attacker_position ?? null,
          ragdollVelocity: rag?.ragdoll_velocity ?? null,
          ragdollForce: rag?.ragdoll_force ?? null,
          forceIsDirection: rag?.force_is_direction ?? false,
          deathYaw: rag?.death_yaw ?? null,
        });
      }
    }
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

  return perRound.map((events, roundKey) => {
    events.sort((a, b) => a.tick - b.tick);
    return { roundKey, events };
  });
}

function queryRoundDecalHistory(
  buckets: readonly RoundDecalBucket[],
  rounds: readonly TickRange[] | undefined,
  tick: number,
  cache: RoundDecalCache,
): { readonly events: readonly NativeCombatEvent[]; readonly revision: number } {
  const roundIdx = resolveRoundIndex(rounds, tick);
  const bucket = roundIdx >= 0 ? buckets[roundIdx] : undefined;
  const roundKey = bucket?.roundKey ?? -1;

  let count = 0;
  if (bucket !== undefined && bucket.events.length > 0) {
    // Upper bound binary search: number of events with ev.tick <= tick.
    let lo = 0;
    let hi = bucket.events.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (bucket.events[mid]!.tick <= tick) lo = mid + 1;
      else hi = mid;
    }
    count = lo;
  }

  if (cache.source === buckets && cache.roundKey === roundKey && cache.count === count) {
    return { events: cache.events, revision: cache.revision };
  }

  const nextEvents =
    bucket === undefined || count === 0
      ? EMPTY_EVENTS
      : count === bucket.events.length
        ? bucket.events
        : bucket.events.slice(0, count);
  cache.source = buckets;
  cache.roundKey = roundKey;
  cache.count = count;
  cache.revision += 1;
  cache.events = nextEvents;
  return { events: nextEvents, revision: cache.revision };
}

function buildFrameSnapshot(
  frames: readonly ReplayFrameRecord[],
  bulletTraces: readonly ReplayBulletTrace[],
  heDetonations: readonly ReplayHeDetonation[],
  dynamicProps: Scene3DState['dynamicProps'],
  replayEvents: PlayerReplayEvents | undefined,
  rounds: readonly TickRange[] | undefined,
  droppedWeaponSchedules: readonly RoundDropSchedule[],
  breakableTransitions: readonly BreakableTransition[],
  bombTransitions: readonly BombTransition[],
  roundDecalBuckets: readonly RoundDecalBucket[],
  roundDecalCache: RoundDecalCache,
  cameraSamples: readonly CameraSample[] | null,
  cameraDiagnostics: readonly CameraPoseDiagnostic[] | null,
  cameraPath: readonly NativeCameraSample[],
  cameraAspectRatio: number | null,
  tick: number,
  tickRate: number,
  mode: Scene3DMode,
  selectedPlayerId: string | null,
  showPlayers: boolean,
  showUtilities: boolean,
  showBomb: boolean,
  cutaway: boolean,
): NativeSceneFrameSnapshot {
  const players: NativePlayerState[] = [];
  const utilities: NativeUtilityState[] = [];
  const tracers: NativeTracerState[] = [];
  const events: NativeCombatEvent[] = [];
  let bomb: NativeBombState | null = null;
  const safeTickRate = Math.max(1, tickRate);
  const eventWindowTicks = safeTickRate * 0.25;

  if (frames.length > 0) {
    const idx = Math.max(0, frameIndexAtTick(frames, tick));
    const frameA = frames[idx]!;
    const frameB = frames[Math.min(frames.length - 1, idx + 1)]!;
    const span = frameB.tick - frameA.tick;
    const alpha = span > 0 ? Math.max(0, Math.min(1, (tick - frameA.tick) / span)) : 0;
    const dtSec = span > 0 ? span / safeTickRate : 0;
    const nextPlayersById = new Map(frameB.players.map((p) => [p.id, p]));
    const firingPlayers = new Set<string>();
    const playerTeams = new Map<string, string>();

    if (frameA.weapon_fires !== undefined) {
      for (const wf of frameA.weapon_fires) {
        if (tick - wf.tick >= 0 && tick - wf.tick <= eventWindowTicks) {
          firingPlayers.add(wf.player_id);
          events.push({
            kind: 'fire',
            tick: wf.tick,
            playerId: wf.player_id,
            weaponItemDef: wf.weapon_item,
            silenced: wf.silenced,
          });
        }
      }
    }

    for (const p of frameA.players) {
      const next = nextPlayersById.get(p.id);
      const interp = next !== undefined && next.alive === p.alive && alpha > 0;
      const team = p.side === 'CT' || p.side === 'T' ? p.side : p.team;
      playerTeams.set(p.id, team);

      const velocity: readonly [number, number, number] =
        next !== undefined && next.alive === p.alive && dtSec > 1e-4
          ? [
            (next.position[0] - p.position[0]) / dtSec,
            (next.position[1] - p.position[1]) / dtSec,
            (next.position[2] - p.position[2]) / dtSec,
          ]
          : [0, 0, 0];

      const motion = p.motion;
      const inv = p.inventory;
      let glove: NativeGloveState | null = null;
      if (inv?.glove !== null && inv?.glove !== undefined) {
        const dec = decodeInventoryItemCosmetics(inv.glove);
        glove = { itemDef: inv.glove.item, paint: dec.paint };
      }

      const inventoryWeapons: NativeInventoryWeapon[] = [];
      let activeStickers: readonly NativeStickerState[] = [];
      let activeStattrak: number | null = null;
      let activeNametag: string | null = null;
      let activeCharm: NativeCharmState | null = null;
      let activePaint: NativePaintState | null =
        p.weapon_paint !== null
          ? { kit: p.weapon_paint.kit, seed: p.weapon_paint.seed, wear: p.weapon_paint.wear }
          : null;

      if (inv !== undefined) {
        for (const item of inv.weapons) {
          const dec = decodeInventoryItemCosmetics(item);
          inventoryWeapons.push({
            itemDef: item.item,
            active: item.active,
            paint: dec.paint,
            stickers: dec.stickers,
            stattrak: dec.stattrak,
            nametag: item.name,
            charm: dec.charm,
          });
          if (item.active || (p.weapon_item !== null && item.item === p.weapon_item)) {
            if (activePaint === null && dec.paint !== null) activePaint = dec.paint;
            if (activeStickers.length === 0 && dec.stickers.length > 0) activeStickers = dec.stickers;
            if (activeStattrak === null && dec.stattrak !== null) activeStattrak = dec.stattrak;
            if (activeNametag === null && item.name !== null) activeNametag = item.name;
            if (activeCharm === null && dec.charm !== null) activeCharm = dec.charm;
          }
        }
      }

      const flashRemaining = motion?.flash_remaining ?? 0;
      const flashMaxAlpha = motion?.flash_max_alpha ?? 0;
      const flashOnsetTick = motion?.flash_onset_tick ?? null;
      const flashDuration =
        flashOnsetTick !== null
          ? Math.max(0, flashRemaining + (tick - flashOnsetTick) / safeTickRate)
          : 0;
      const nextFlashOnset = next?.motion?.flash_onset_tick ?? null;
      const flashCaptureOnsetTick =
        nextFlashOnset !== null && nextFlashOnset > tick ? nextFlashOnset : null;

      players.push({
        id: p.id,
        team,
        alive: p.alive,
        position: interp
          ? [
            p.position[0] + (next.position[0] - p.position[0]) * alpha,
            p.position[1] + (next.position[1] - p.position[1]) * alpha,
            p.position[2] + (next.position[2] - p.position[2]) * alpha,
          ]
          : [p.position[0], p.position[1], p.position[2]],
        yaw: interp ? lerpAngleDeg(p.yaw, next.yaw, alpha) : p.yaw,
        pitch: interp ? p.pitch + (next.pitch - p.pitch) * alpha : p.pitch,
        duck: interp ? p.duck + (next.duck - p.duck) * alpha : p.duck,
        health: p.health,
        weapon: p.weapon || null,
        hasC4: frameA.bomb?.carrier_id === p.id,
        velocity,
        onGround: motion?.airborne !== true,
        onLadder: motion?.on_ladder ?? false,
        eyeOffsetZ: motion?.eye_offset_z ?? null,
        aimPunch: motion !== undefined ? [motion.aim_punch_pitch, motion.aim_punch_yaw] : [0, 0],
        viewPunch: motion?.view_punch ?? [0, 0, 0],
        zoomLevel: motion?.zoom_level ?? (motion?.scoped === true ? 1 : 0),
        flashAlpha: flashMaxAlpha,
        flashMaxAlpha,
        flashDuration,
        flashRemaining,
        flashOnsetTick,
        flashCaptureOnsetTick,
        leftHanded: motion?.left_handed ?? false,
        viewmodelFov: motion?.viewmodel_fov ?? null,
        reloading: motion?.reloading ?? false,
        firing: firingPlayers.has(p.id),
        activeWeaponAmmo: motion?.active_weapon_ammo ?? null,
        pinPulled: motion?.pin_pulled ?? false,
        planting: motion?.planting ?? false,
        defusing: motion?.defusing ?? false,
        characterDef: p.character,
        meshGroupMask: inv?.mesh_group_mask ?? null,
        glove,
        weaponItemDef: p.weapon_item,
        weaponPaint: activePaint,
        weaponStickers: activeStickers,
        weaponStattrak: activeStattrak,
        weaponNametag: activeNametag,
        weaponCharm: activeCharm,
        inventory: inventoryWeapons,
      });
    }

    const nextProjById = new Map(frameB.projectiles.map((pr) => [pr.id, pr]));
    for (const proj of frameA.projectiles) {
      if (!proj.active) continue;
      const flying = proj.phase === 'flying';
      const remaining = Math.max(0, proj.end_tick - tick) / safeTickRate;
      const ageSec = Math.max(0, tick - proj.start_tick) / safeTickRate;
      const durationSec = proj.end_tick > proj.start_tick ? (proj.end_tick - proj.start_tick) / safeTickRate : null;
      const fadeAlpha = flying ? 1 : Math.min(1, Math.max(0.15, remaining / 1.2));
      const kindLower = proj.kind.toLowerCase();
      const ownerTeam = proj.owner_id !== null ? (playerTeams.get(proj.owner_id) ?? null) : null;
      const nextProj = nextProjById.get(proj.id);
      const projVelocity: readonly [number, number, number] | null =
        flying && nextProj !== undefined && dtSec > 1e-4
          ? [
            (nextProj.position[0] - proj.position[0]) / dtSec,
            (nextProj.position[1] - proj.position[1]) / dtSec,
            (nextProj.position[2] - proj.position[2]) / dtSec,
          ]
          : null;

      if (proj.flames.length > 0) {
        utilities.push({
          id: proj.id,
          team: ownerTeam,
          kind: kindLower.includes('incendiary') ? 'incendiary' : 'molotov',
          position: [proj.position[0], proj.position[1], proj.position[2]],
          radius: proj.radius ?? 120,
          alpha: fadeAlpha,
          flying: false,
          ageSec,
          durationSec,
          fireCells: proj.flames,
        });
      } else {
        const smoke = sampleSmokeKeyframes(proj.smoke_field, tick);
        const smokeColor: readonly [number, number, number] | null =
          proj.smoke_color !== undefined
            ? [
              Math.pow(Math.max(0, Math.min(255, proj.smoke_color[0])) / 255, 2.2),
              Math.pow(Math.max(0, Math.min(255, proj.smoke_color[1])) / 255, 2.2),
              Math.pow(Math.max(0, Math.min(255, proj.smoke_color[2])) / 255, 2.2),
            ]
            : null;
        utilities.push({
          id: proj.id,
          team: ownerTeam,
          kind: kindLower,
          position: [proj.position[0], proj.position[1], proj.position[2]],
          radius: proj.radius ?? (kindLower === 'smoke' ? 144 : 72),
          alpha: fadeAlpha,
          flying,
          ageSec,
          durationSec,
          smokeField: smoke.smokeField,
          prevSmokeField: smoke.prevSmokeField,
          smokeFieldMix: smoke.smokeFieldMix,
          smokeColor,
          velocity: projVelocity,
        });
      }
    }

    if (frameA.bomb !== null) {
      const plantedAtTick = latestBombPlantTick(bombTransitions, rounds, tick);
      bomb = {
        position: [frameA.bomb.position[0], frameA.bomb.position[1], frameA.bomb.position[2]],
        phase: frameA.bomb.state,
        plantedAtTick,
        explodeAtTick: plantedAtTick !== null ? plantedAtTick + C4_TIMER_SECONDS * safeTickRate : null,
        holderId: frameA.bomb.carrier_id,
      };
    }
  }

  const heWindow = safeTickRate * 0.45;
  for (const he of heDetonations) {
    const dt = tick - he.tick;
    if (dt >= 0 && dt <= heWindow) {
      const progress = dt / heWindow;
      utilities.push({
        kind: 'hegrenade',
        position: [he.position[0], he.position[1], he.position[2]],
        radius: 35 + progress * 140,
        alpha: 1 - progress,
        flying: false,
        ageSec: dt / safeTickRate,
      });
    }
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'grenadeDetonate',
        tick: he.tick,
        grenade: 'hegrenade',
        position: [he.position[0], he.position[1], he.position[2]],
      });
    }
  }

  const tracerWindow = safeTickRate * 0.18;
  for (const tr of bulletTraces) {
    const dt = tick - tr.tick;
    if (dt >= 0 && dt <= tracerWindow) {
      tracers.push({
        start: [tr.start[0], tr.start[1], tr.start[2]],
        end: [tr.end[0], tr.end[1], tr.end[2]],
        alpha: 1 - dt / tracerWindow,
      });
    }
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'impact',
        tick: tr.tick,
        start: [tr.start[0], tr.start[1], tr.start[2]],
        end: [tr.end[0], tr.end[1], tr.end[2]],
      });
    }
  }

  if (replayEvents?.hurtEvents !== undefined) {
    for (const raw of replayEvents.hurtEvents) {
      if (!isHurtEvent(raw)) continue;
      const dt = tick - raw.tick;
      if (dt >= 0 && dt <= eventWindowTicks) {
        events.push({
          kind: 'hurt',
          tick: raw.tick,
          victimId: raw.victim_player_id,
          attackerId: raw.attacker_player_id,
          damage: raw.damage,
          hitgroup: raw.hitgroup,
          headshot: raw.headshot,
          armorDamage: raw.armor_damage,
        });
      }
    }
  }

  if (replayEvents?.deathEvents !== undefined) {
    for (const raw of replayEvents.deathEvents) {
      if (!isDeathEvent(raw)) continue;
      const dt = tick - raw.tick;
      if (dt >= 0 && dt <= eventWindowTicks) {
        const rag = raw.ragdoll ?? null;
        events.push({
          kind: 'kill',
          tick: raw.tick,
          victimId: raw.victim_player_id,
          attackerId: raw.attacker_player_id,
          headshot: raw.headshot,
          hitgroup: raw.hitgroup,
          victimPosition: rag?.victim_position ?? null,
          attackerPosition: rag?.attacker_position ?? null,
          ragdollVelocity: rag?.ragdoll_velocity ?? null,
          ragdollForce: rag?.ragdoll_force ?? null,
          forceIsDirection: rag?.force_is_direction ?? false,
          deathYaw: rag?.death_yaw ?? null,
        });
      }
    }
  }

  for (const bt of breakableTransitions) {
    const dt = tick - bt.tick;
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'breakable',
        tick: bt.tick,
        entityIndex: bt.entityIndex,
        position: bt.position,
      });
    }
  }

  for (const bombEv of bombTransitions) {
    const dt = tick - bombEv.tick;
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'bomb',
        tick: bombEv.tick,
        event: bombEv.event,
        position: bombEv.position,
      });
    }
  }

  const droppedWeapons = droppedWeaponsAtTick(droppedWeaponSchedules, rounds, tick);
  const roundDecals = queryRoundDecalHistory(roundDecalBuckets, rounds, tick, roundDecalCache);

  const propStates: NativePropState[] = [];
  if (dynamicProps !== undefined) {
    for (const prop of dynamicProps) {
      const state = interpolateDynamicPropState(prop, tick);
      propStates.push({
        entityIndex: prop.id,
        kind: prop.kind,
        spawnOrigin: prop.spawn_origin,
        name: prop.name,
        visible: state.intact,
        angles: state.angles,
      });
    }
  }

  return {
    tick,
    tickRate,
    roundNumber: resolveRoundNumber(rounds, tick),
    flashMode: DEFAULT_FLASH_MODE,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway: mode === SCENE3D_MODES.camera ? false : cutaway,
    cameraAspectRatio,
    cameraPose: sampleCameraAtTick(cameraSamples, cameraDiagnostics, tick),
    cameraPath: mode === SCENE3D_MODES.camera ? [] : cameraPath,
    players,
    utilities,
    tracers,
    bomb,
    dynamicProps: propStates,
    droppedWeapons,
    events,
    roundDecalEvents: roundDecals.events,
    roundDecalRevision: roundDecals.revision,
  };
}

function paintFramePacket(canvas: HTMLCanvasElement, buffer: ArrayBuffer): boolean {
  if (buffer.byteLength < 8) return false;
  const header = new Uint32Array(buffer, 0, 2);
  const width = header[0] ?? 0;
  const height = header[1] ?? 0;
  if (width < 2 || height < 2 || buffer.byteLength < 8 + width * height * 4) return false;
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
  const ctx = canvas.getContext('2d', { alpha: false });
  if (ctx === null) return false;
  const pixels = new Uint8ClampedArray(buffer, 8, width * height * 4);
  ctx.putImageData(new ImageData(pixels, width, height), 0, 0);
  return true;
}

export interface Scene3DViewProps {
  readonly mapName: string | null;
  readonly frames: readonly ReplayFrameRecord[];
  readonly bulletTraces: readonly ReplayBulletTrace[];
  readonly heDetonations: readonly ReplayHeDetonation[];
  readonly dynamicProps?: Scene3DState['dynamicProps'];
  readonly replayEvents?: PlayerReplayEvents | undefined;
  readonly rounds?: readonly TickRange[] | undefined;
  readonly tick: number;
  readonly readTick?: (() => number) | null;
  readonly playing?: boolean;
  readonly seekRevision?: number;
  readonly tickRate: number;
  readonly selectedPlayerId: string | null;
  readonly onSelectPlayer?: (playerId: string) => void;
  readonly cameraSamples?: readonly CameraSample[] | null;
  readonly cameraAspectRatio?: number | null;
  readonly cameraDiagnostics?: readonly CameraPoseDiagnostic[] | null;
  readonly showPlayers?: boolean;
  readonly showUtilities?: boolean;
  readonly showBomb?: boolean;
  readonly className?: string;
  readonly initialMode?: Scene3DMode;
  readonly onFramePresented?: (tick: number) => void;
  readonly showControls?: boolean;
  readonly showTopBar?: boolean;
  readonly mode?: Scene3DMode;
  readonly onModeChange?: (mode: Scene3DMode) => void;
  readonly cutaway?: boolean;
  readonly onCutawayChange?: (cutaway: boolean) => void;
  readonly resetToken?: number;
  readonly onRendererReadyChange?: (ready: boolean) => void;
  readonly presented?: boolean;
  readonly active?: boolean;
  readonly frameStyle?: CSSProperties | undefined;
}

export function Scene3DView({
  mapName,
  frames,
  heDetonations,
  bulletTraces,
  dynamicProps,
  replayEvents,
  rounds,
  tick,
  tickRate,
  selectedPlayerId,
  onSelectPlayer,
  cameraSamples = null,
  cameraAspectRatio = null,
  cameraDiagnostics = null,
  showPlayers = true,
  showUtilities = true,
  showBomb = true,
  className,
  initialMode = SCENE3D_MODES.free,
  readTick = null,
  onFramePresented,
  showControls = true,
  showTopBar,
  mode: controlledMode,
  onModeChange,
  cutaway: controlledCutaway,
  onCutawayChange,
  resetToken = 0,
  onRendererReadyChange,
  presented = true,
  active = true,
  frameStyle,
  playing = false,
  seekRevision = 0,
}: Scene3DViewProps) {
  const quality = useScene3DQuality();
  const [internalMode, setInternalMode] = useState<Scene3DMode>(initialMode);
  const [internalCutaway, setInternalCutaway] = useState(false);
  const mode = controlledMode ?? internalMode;
  const setMode = onModeChange ?? setInternalMode;
  const cutaway = controlledCutaway ?? internalCutaway;
  const setCutaway = onCutawayChange ?? setInternalCutaway;

  const [viewportId] = useState(allocateViewportId);

  const viewportRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const sizeRef = useRef<{ width: number; height: number }>({ width: 0, height: 0 });
  const pendingPresentedTickRef = useRef<number | null>(null);
  const lastPushedTickRef = useRef<number>(Number.NaN);
  const pumpRef = useRef<{ inFlight: boolean; dirty: boolean; disposed: boolean }>({
    inFlight: false,
    dirty: false,
    disposed: false,
  });
  const dragRef = useRef<{ pointerId: number; button: number; x: number; y: number; moved: boolean } | null>(null);
  const pressedKeysRef = useRef<Set<string>>(new Set());
  const wakeFlyLoopRef = useRef<(() => void) | null>(null);

  const [mapLoad, setMapLoad] = useState<{
    readonly requestKey: string | null;
    readonly status: 'ready' | 'error';
    readonly error: string | null;
    readonly info: NativeRendererInfo | null;
  }>({ requestKey: null, status: 'ready', error: null, info: null });
  const [retryCounter, setRetryCounter] = useState(0);

  const api = getNativeScene3DApi();
  // Active viewports (including hidden pre-warm slots where active=true, presented=false) render!
  // Frozen presented slots (active=false, presented=true) keep their painted canvas until unmounted.
  const shouldRender = active;
  const activeMapKey = api.available && mapName !== null ? `${mapName}#${retryCounter}` : null;
  const loadingMap = activeMapKey !== null && mapLoad.requestKey !== activeMapKey;
  const errorText = activeMapKey !== null && mapLoad.requestKey === activeMapKey ? mapLoad.error : null;
  const rendererInfo = activeMapKey !== null && mapLoad.requestKey === activeMapKey ? mapLoad.info : null;

  const cameraPath = useMemo(
    () => buildCameraPathSamples(cameraSamples, cameraDiagnostics),
    [cameraSamples, cameraDiagnostics],
  );
  const droppedWeaponSchedules = useMemo(
    () => buildDroppedWeaponSchedules(frames, replayEvents, rounds, tickRate),
    [frames, replayEvents, rounds, tickRate],
  );
  const breakableTransitions = useMemo(
    () => buildBreakableTransitions(dynamicProps),
    [dynamicProps],
  );
  const bombTransitions = useMemo(
    () => buildBombTransitions(frames, rounds),
    [frames, rounds],
  );
  const roundDecalBuckets = useMemo(
    () => buildRoundDecalBuckets(rounds, bulletTraces, heDetonations, replayEvents, bombTransitions),
    [rounds, bulletTraces, heDetonations, replayEvents, bombTransitions],
  );
  const roundDecalCacheRef = useRef<RoundDecalCache>({
    roundKey: -2,
    count: -1,
    revision: 0,
    events: EMPTY_EVENTS,
    source: null,
  });

  const shouldRenderRef = useRef(shouldRender);
  const loadingMapRef = useRef(loadingMap);
  useLayoutEffect(() => {
    shouldRenderRef.current = shouldRender;
    loadingMapRef.current = loadingMap;
  });

  // Register and dispose this viewport session independently without unloading the shared GPU map.
  useEffect(() => {
    const pump = pumpRef.current;
    pump.disposed = false;
    if (api.available) {
      void api.createViewport(viewportId);
    }
    return () => {
      pump.disposed = true;
      pump.dirty = false;
      if (api.available) {
        void api.destroyViewport(viewportId);
      }
    };
  }, [api, viewportId]);

  const stateRef = useRef({
    frames,
    bulletTraces,
    heDetonations,
    dynamicProps,
    replayEvents,
    rounds,
    droppedWeaponSchedules,
    breakableTransitions,
    bombTransitions,
    roundDecalBuckets,
    cameraSamples,
    cameraDiagnostics,
    cameraPath,
    cameraAspectRatio,
    tick,
    readTick,
    tickRate,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
    onFramePresented,
  });
  useLayoutEffect(() => {
    stateRef.current = {
      frames,
      bulletTraces,
      heDetonations,
      dynamicProps,
      replayEvents,
      rounds,
      droppedWeaponSchedules,
      breakableTransitions,
      bombTransitions,
      roundDecalBuckets,
      cameraSamples,
      cameraDiagnostics,
      cameraPath,
      cameraAspectRatio,
      tick,
      readTick,
      tickRate,
      mode,
      selectedPlayerId,
      showPlayers,
      showUtilities,
      showBomb,
      cutaway,
      onFramePresented,
    };
  });

  // Coalesced offscreen frame pump: never stacks overlapping IPC calls and fires onFramePresented
  // ONLY AFTER renderFrame resolves and paintFramePacket draws the canvas.
  const requestRender = useCallback(() => {
    if (!api.available || !shouldRenderRef.current || loadingMapRef.current) return;
    const pump = pumpRef.current;
    if (pump.disposed) return;
    if (pump.inFlight) {
      pump.dirty = true;
      return;
    }
    const { width, height } = sizeRef.current;
    if (width < 2 || height < 2) return;
    pump.inFlight = true;
    pump.dirty = false;

    const drain = () => {
      const dims = sizeRef.current;
      if (pump.disposed || !shouldRenderRef.current || loadingMapRef.current || dims.width < 2 || dims.height < 2) {
        pump.inFlight = false;
        pump.dirty = false;
        return;
      }
      const tickForFrame = pendingPresentedTickRef.current;
      void api
        .renderFrame(viewportId, dims.width, dims.height)
        .then((packet) => {
          if (pump.disposed || canvasRef.current === null || !(packet instanceof ArrayBuffer)) {
            return;
          }
          const painted = paintFramePacket(canvasRef.current, packet);
          if (painted && tickForFrame !== null) {
            if (pendingPresentedTickRef.current === tickForFrame) {
              pendingPresentedTickRef.current = null;
            }
            stateRef.current.onFramePresented?.(tickForFrame);
          }
        })
        .catch(() => {
          // Renderer temporarily unavailable (e.g. shutting down).
        })
        .finally(() => {
          if (pump.dirty && !pump.disposed && shouldRenderRef.current) {
            pump.dirty = false;
            drain();
          } else {
            pump.inFlight = false;
          }
        });
    };

    drain();
  }, [api, viewportId]);

  // Track viewport size in physical pixels and re-render cleanly on resize.
  useLayoutEffect(() => {
    const el = viewportRef.current;
    if (el === null || !api.available) return;
    const measure = () => {
      const r = el.getBoundingClientRect();
      const dpr = Math.min(window.devicePixelRatio || 1, 1.5);
      const nextW = Math.max(0, Math.round(r.width * dpr));
      const nextH = Math.max(0, Math.round(r.height * dpr));
      if (nextW !== sizeRef.current.width || nextH !== sizeRef.current.height) {
        sizeRef.current = { width: nextW, height: nextH };
        if (nextW >= 2 && nextH >= 2) {
          requestRender();
        }
      }
    };
    measure();
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => measure());
    ro?.observe(el);
    window.addEventListener('resize', measure);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', measure);
    };
  }, [api.available, shouldRender, requestRender]);

  // Push render quality settings for this viewport session and trigger a fresh frame.
  useEffect(() => {
    if (!api.available) return;
    void api.setQuality(viewportId, toNativeRenderQuality(quality)).then(() => requestRender());
  }, [api, viewportId, quality, requestRender]);

  const onRendererReadyChangeRef = useRef(onRendererReadyChange);
  useLayoutEffect(() => {
    onRendererReadyChangeRef.current = onRendererReadyChange;
  });

  // Load map into the shared GPU scene (never calls unloadMap when a single viewport has mapName=null).
  useEffect(() => {
    if (!api.available) {
      onRendererReadyChangeRef.current?.(false);
      return;
    }
    if (mapName === null || activeMapKey === null) {
      onRendererReadyChangeRef.current?.(true);
      requestRender();
      return;
    }
    let cancelled = false;
    onRendererReadyChangeRef.current?.(false);
    void (async () => {
      try {
        await api.loadMap(mapName);
        if (cancelled) return;
        const info = await api.info().catch(() => null);
        if (cancelled) return;
        setMapLoad({ requestKey: activeMapKey, status: 'ready', error: null, info });
        onRendererReadyChangeRef.current?.(true);
      } catch (err) {
        if (cancelled) return;
        setMapLoad({
          requestKey: activeMapKey,
          status: 'error',
          error: err instanceof Error ? err.message : String(err),
          info: null,
        });
        onRendererReadyChangeRef.current?.(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [api, mapName, activeMapKey, requestRender]);

  // Reset camera when parent bumps resetToken.
  useEffect(() => {
    if (resetToken <= 0 || !api.available) return;
    void api.cameraInput(viewportId, { kind: 'reset' }).then(() => requestRender());
  }, [api, viewportId, resetToken, requestRender]);

  const pushFrame = useCallback(
    (explicitTick?: number) => {
      const s = stateRef.current;
      const currentTick = explicitTick ?? s.readTick?.() ?? s.tick;
      lastPushedTickRef.current = currentTick;
      if (!api.available) {
        s.onFramePresented?.(currentTick);
        return;
      }
      const snapshot = buildFrameSnapshot(
        s.frames,
        s.bulletTraces,
        s.heDetonations,
        s.dynamicProps,
        s.replayEvents,
        s.rounds,
        s.droppedWeaponSchedules,
        s.breakableTransitions,
        s.bombTransitions,
        s.roundDecalBuckets,
        roundDecalCacheRef.current,
        s.cameraSamples,
        s.cameraDiagnostics,
        s.cameraPath,
        s.cameraAspectRatio,
        currentTick,
        s.tickRate,
        s.mode,
        s.selectedPlayerId,
        s.showPlayers,
        s.showUtilities,
        s.showBomb,
        s.cutaway,
      );
      void api.setFrame(viewportId, snapshot).then(() => {
        pendingPresentedTickRef.current = currentTick;
        requestRender();
      });
    },
    [api, viewportId, requestRender],
  );

  useEffect(() => {
    if (!active || loadingMap) return;
    pushFrame(tick);
  }, [
    active,
    loadingMap,
    pushFrame,
    tick,
    seekRevision,
    frames,
    bulletTraces,
    heDetonations,
    dynamicProps,
    replayEvents,
    rounds,
    cameraSamples,
    cameraDiagnostics,
    cameraPath,
    cameraAspectRatio,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway,
  ]);

  // Continuous rAF tick sync during playback (deduplicated by lastTick & paused when document.hidden)
  // and focused-viewport WASD/QE flight.
  useEffect(() => {
    if (!active || !api.available) return;
    const keys = pressedKeysRef.current;
    let rafId = 0;
    let lastMs = performance.now();

    const step = (now: number) => {
      rafId = 0;
      if (typeof document !== 'undefined' && document.hidden) return;
      const dt = Math.min(0.1, Math.max(0.001, (now - lastMs) / 1000));
      lastMs = now;
      if (playing) {
        const nextTick = stateRef.current.readTick?.() ?? stateRef.current.tick;
        if (nextTick !== lastPushedTickRef.current) {
          pushFrame(nextTick);
        }
      }
      if (keys.size > 0 && stateRef.current.mode === SCENE3D_MODES.free) {
        const forward = (keys.has('KeyW') ? 1 : 0) - (keys.has('KeyS') ? 1 : 0);
        const right = (keys.has('KeyD') ? 1 : 0) - (keys.has('KeyA') ? 1 : 0);
        const up = (keys.has('KeyE') ? 1 : 0) - (keys.has('KeyQ') ? 1 : 0);
        if (forward !== 0 || right !== 0 || up !== 0) {
          void api
            .cameraInput(viewportId, { kind: 'move', forward, right, up, dt })
            .then(() => requestRender());
        }
      }
      if (playing || keys.size > 0) {
        rafId = requestAnimationFrame(step);
      }
    };

    const wake = () => {
      if (rafId !== 0) return;
      if (typeof document !== 'undefined' && document.hidden) return;
      if (playing || keys.size > 0) {
        lastMs = performance.now();
        rafId = requestAnimationFrame(step);
      }
    };

    wakeFlyLoopRef.current = wake;
    const onVisibilityChange = () => {
      if (document.hidden) {
        if (rafId !== 0) {
          cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else {
        wake();
      }
    };

    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }
    if (playing || keys.size > 0) {
      wake();
    }
    return () => {
      wakeFlyLoopRef.current = null;
      if (rafId !== 0) cancelAnimationFrame(rafId);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      keys.clear();
    };
  }, [active, api, viewportId, playing, pushFrame, requestRender]);

  const handleViewportKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    if (event.metaKey || event.ctrlKey || event.altKey) return;

    const arrow = ARROW_PAN_DELTA[event.key];
    if (arrow !== undefined) {
      event.preventDefault();
      event.stopPropagation();
      void api
        .cameraInput(viewportId, { kind: 'pan', dx: arrow[0], dy: arrow[1] })
        .then(() => requestRender());
      return;
    }

    if (mode === SCENE3D_MODES.free && FLY_KEYS.has(event.code)) {
      event.preventDefault();
      event.stopPropagation();
      pressedKeysRef.current.add(event.code);
      wakeFlyLoopRef.current?.();
    }
  };

  const handleViewportKeyUp = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (FLY_KEYS.has(event.code)) {
      pressedKeysRef.current.delete(event.code);
    }
  };

  const handleViewportBlur = () => {
    pressedKeysRef.current.clear();
  };

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    event.currentTarget.focus({ preventScroll: true });
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      pointerId: event.pointerId,
      button: event.button,
      x: event.clientX,
      y: event.clientY,
      moved: false,
    };
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId || !api.available) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (Math.abs(dx) > 2 || Math.abs(dy) > 2) drag.moved = true;
    drag.x = event.clientX;
    drag.y = event.clientY;
    if (drag.button === 2 || drag.button === 1 || event.shiftKey) {
      void api.cameraInput(viewportId, { kind: 'pan', dx, dy }).then(() => requestRender());
    } else {
      void api.cameraInput(viewportId, { kind: 'orbit', dx, dy }).then(() => requestRender());
    }
  };

  const handlePointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId) return;
    dragRef.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    if (!drag.moved && drag.button === 0 && onSelectPlayer !== undefined && api.available) {
      const rect = event.currentTarget.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        const u = (event.clientX - rect.left) / rect.width;
        const v = (event.clientY - rect.top) / rect.height;
        void api.pickPlayer(viewportId, u, v).then((picked) => {
          if (picked !== null) onSelectPlayer(picked);
        });
      }
    }
  };

  const handleWheel = (event: ReactWheelEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    void api.cameraInput(viewportId, { kind: 'zoom', delta: event.deltaY }).then(() => requestRender());
  };

  const isCameraMode = mode === SCENE3D_MODES.camera;
  const hasTarget = frames[frameIndexAtTick(frames, tick)]?.players.some((player) => player.id === selectedPlayerId) === true;
  const hasCamera = cameraSamples !== null && cameraSamples.length > 0;
  const missingPose = !loadingMap && errorText === null && isCameraMode && !hasTarget && !hasCamera;
  const renderTopBar = showTopBar ?? showControls;

  return (
    <div
      className={cn(
        'relative flex min-h-0 flex-1 flex-col overflow-hidden select-none text-on-media',
        presented ? 'bg-media' : 'bg-transparent',
        className,
      )}
      data-scene3d-root=""
      data-scene3d-viewport-id={viewportId}
      data-scene3d-native={api.available ? 'true' : 'false'}
      aria-hidden={!presented && !active}
    >
      {renderTopBar && (
        <div className="z-10 flex flex-none flex-wrap items-center justify-between gap-2 border-b border-divider bg-surface-chrome px-3 py-1.5 text-xs text-text">
          <div className="flex flex-wrap items-center gap-2">
            <NativeSelect
              size="sm"
              className="w-auto min-w-0"
              aria-label={t`3D 视角`}
              value={mode}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DMode(value)) {
                  setMode(value);
                  if (api.available) {
                    void api.cameraInput(viewportId, { kind: 'setMode', mode: value }).then(() => requestRender());
                  }
                }
              }}
            >
              <option value={SCENE3D_MODES.free}><Trans>自由视角</Trans></option>
              <option value={SCENE3D_MODES.follow} disabled={!hasTarget}><Trans>跟随选手</Trans></option>
              <option value={SCENE3D_MODES.camera} disabled={!hasTarget && !hasCamera}>
                {hasCamera ? t`机位视角` : t`第一人称视角`}
              </option>
            </NativeSelect>
            {!isCameraMode && (
              <Checkbox size="sm" checked={cutaway} disabled={!hasTarget} onChange={setCutaway}>
                <Trans>隐藏屋顶</Trans>
              </Checkbox>
            )}
            {!isCameraMode && (
              <Button
                variant="ghost"
                size="sm"
                disabled={loadingMap}
                onClick={() => {
                  if (api.available) {
                    void api.cameraInput(viewportId, { kind: 'reset' }).then(() => requestRender());
                  }
                }}
              >
                <Trans>复位视角</Trans>
              </Button>
            )}
          </div>
          <div className="flex items-center gap-2">
            {rendererInfo !== null && (
              <span className="hidden text-[11px] text-neutral-500 xl:inline">
                {rendererInfo.backend} · {rendererInfo.adapterName}
              </span>
            )}
            <Scene3DQualityPopover />
          </div>
        </div>
      )}

      {/* Offscreen Vulkan wgpu frame presentation surface */}
      <div
        ref={viewportRef}
        tabIndex={isCameraMode || !presented ? -1 : 0}
        role={isCameraMode ? 'img' : 'application'}
        aria-label={isCameraMode ? (hasCamera ? t`机位视角` : t`第一人称视角`) : t`3D 原生地图视图`}
        data-native-3d-viewport={api.available && shouldRender ? 'visible' : 'hidden'}
        className={cn(
          'relative min-h-0 flex-1 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent',
          presented ? 'bg-media' : 'bg-transparent',
          !isCameraMode ? 'cursor-grab active:cursor-grabbing' : '',
        )}
        onKeyDown={handleViewportKeyDown}
        onKeyUp={handleViewportKeyUp}
        onBlur={handleViewportBlur}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onContextMenu={(event) => event.preventDefault()}
        onWheel={handleWheel}
      >
        <canvas
          ref={canvasRef}
          className={cn('block size-full', !presented && 'pointer-events-none opacity-0')}
          style={{ ...frameStyle, ...(!presented ? { opacity: 0 } : {}) }}
          aria-hidden="true"
          data-scene3d-canvas=""
        />

        {!api.available && active && (
          <div className="absolute inset-0 grid place-items-center bg-media p-6 text-center text-sm text-on-media">
            <p className="max-w-md rounded-md border border-media-divider bg-media/90 px-4 py-3">
              <Trans>原生 3D 视图需要在 Vibe CS 桌面端（Vulkan / DX12）中运行。</Trans>
            </p>
          </div>
        )}

        {api.available && active && loadingMap && (
          <div className="pointer-events-none absolute inset-0 grid place-items-center bg-media/85 p-4">
            <p
              role="status"
              aria-busy="true"
              className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media px-4 py-2 text-xs text-on-media"
            >
              <LoaderCircle className="size-3.5 animate-spin text-accent" aria-hidden="true" />
              <Trans>正在加载原生 3D 地图…</Trans>
            </p>
          </div>
        )}

        {api.available && active && errorText !== null && !loadingMap && (
          <div
            role="alert"
            className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-media/90 p-6 text-center text-sm text-on-media"
          >
            <p className="max-w-md">{errorText}</p>
            <Button
              size="sm"
              variant="media"
              onClick={() => setRetryCounter((n) => n + 1)}
            >
              <Trans>重试</Trans>
            </Button>
          </div>
        )}

        {api.available && active && missingPose && (
          <p
            role="alert"
            className="absolute inset-x-3 top-1/2 -translate-y-1/2 rounded bg-media/90 p-4 text-center text-sm"
          >
            <Trans>当前时刻缺少选手位置，无法预演第一人称画面。</Trans>
          </p>
        )}
      </div>

      {showControls && hasCamera && !isCameraMode && (
        <div className="border-t border-media-divider px-3 py-1.5 text-xs text-on-media-muted">
          <p><Trans>红色路径标出了需要检查的镜头位置。</Trans></p>
        </div>
      )}
    </div>
  );
}
