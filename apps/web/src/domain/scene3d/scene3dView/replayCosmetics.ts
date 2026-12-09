import type { ReplayBulletTrace, ReplayFrameRecord } from '../../../shared/desktop/dto';
import type { ReplayDeathEvent } from '../../../shared/desktop/generated/ReplayDeathEvent';
import type { ReplayHurtEvent } from '../../../shared/desktop/generated/ReplayHurtEvent';
import type { ReplayInventoryItem } from '../../../shared/desktop/generated/ReplayInventoryItem';
import type { ReplaySmokeKeyframe } from '../../../shared/desktop/generated/ReplaySmokeKeyframe';
import { frameIndexAtTick } from '../../map/replayModel';
import type {
  NativeCharmState,
  NativePaintState,
  NativeStickerState,
  NativeTracerState,
} from '../nativeScene3d';

const attrU32Scratch = new Uint32Array(1);
const attrF32Scratch = new Float32Array(attrU32Scratch.buffer);

function rawU32ToF32(raw: number): number {
  attrU32Scratch[0] = raw >>> 0;
  return attrF32Scratch[0] ?? 0;
}

export interface DecodedItemCosmetics {
  readonly paint: NativePaintState | null;
  readonly stickers: readonly NativeStickerState[];
  readonly stattrak: number | null;
  readonly charm: NativeCharmState | null;
}

export function decodeInventoryItemCosmetics(item: ReplayInventoryItem): DecodedItemCosmetics {
  let paintKit: number | null = null;
  let paintSeed = 0;
  let paintWear = 0;
  let stattrak: number | null = null;
  const stickerMap = new Map<number, {
    stickerId: number;
    schemaSlot?: number;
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
    } else if (defIdx >= 290 && defIdx <= 294) {
      const slot = defIdx - 290;
      const st = ensureSticker(slot);
      st.schemaSlot = raw >>> 0;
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
        schemaSlot: st.schemaSlot ?? slot,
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

const cachedByteArrays = new WeakMap<Uint8Array, readonly number[]>();

function toByteArray(cells: Uint8Array | number[]): readonly number[] {
  if (Array.isArray(cells)) {
    return cells;
  }
  const existing = cachedByteArrays.get(cells);
  if (existing !== undefined) {
    return existing;
  }
  const converted = Array.from(cells);
  cachedByteArrays.set(cells, converted);
  return converted;
}

const SMOKE_JOURNAL_HZ = 10;

export function sampleSmokeKeyframes(
  keyframes: readonly ReplaySmokeKeyframe[] | undefined,
  tick: number,
  tickRate = 64,
): {
  readonly smokeField: readonly number[] | null;
  readonly prevSmokeField: readonly number[] | null;
  readonly smokeFieldMix: number;
  readonly smokeClockSec: number | null;
} {
  if (keyframes === undefined || keyframes.length === 0) {
    return { smokeField: null, prevSmokeField: null, smokeFieldMix: 1, smokeClockSec: null };
  }
  let currIdx = 0;
  for (let i = 0; i < keyframes.length; i += 1) {
    if (keyframes[i]!.tick <= tick) currIdx = i;
    else break;
  }
  const curr = keyframes[currIdx]!;
  const safeRate = Math.max(1, tickRate);
  // Matches CS2 `smokeField.ts`: 10 Hz journal blend from `curr.tick`, and rolling turbulence clock
  // anchored to `server_tick` so billowing phase advances continuously with server time.
  const mix = Math.max(0, Math.min(1, ((tick - curr.tick) * SMOKE_JOURNAL_HZ) / safeRate));
  const smokeClockSec = (curr.server_tick + (tick - curr.tick)) / safeRate;
  if (currIdx === 0) {
    return { smokeField: toByteArray(curr.cells), prevSmokeField: null, smokeFieldMix: mix, smokeClockSec };
  }
  const prev = keyframes[currIdx - 1]!;
  return {
    smokeField: toByteArray(curr.cells),
    prevSmokeField: toByteArray(prev.cells),
    smokeFieldMix: mix,
    smokeClockSec,
  };
}

export function isHurtEvent(v: unknown): v is ReplayHurtEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'damage' in v && 'tick' in v;
}

export function isDeathEvent(v: unknown): v is ReplayDeathEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'headshot' in v && 'tick' in v && !('damage' in v);
}

const TRACER_MAX_SECONDS = 0.12;
const TRACER_MATCH_EYE_DIST_SQ = 96 * 96;
const STANDING_EYE_HEIGHT = 64;
const CROUCH_EYE_DELTA = 18;

/**
 * Builds active CS2 bullet tracers in the `[0, 0.12s]` window and matches each trace origin
 * against same-tick `weapon_fires` player eye positions (within 96u) so the native renderer can
 * anchor the tracer to the weapon muzzle, skip silenced shots, and enforce CS2 rifle 1-in-3 cadence.
 */
export function buildActiveTracers(
  frames: readonly ReplayFrameRecord[],
  bulletTraces: readonly ReplayBulletTrace[],
  tick: number,
  safeTickRate: number,
): NativeTracerState[] {
  const tracers: NativeTracerState[] = [];
  const tracerWindow = safeTickRate * TRACER_MAX_SECONDS;
  for (const tr of bulletTraces) {
    const dt = tick - tr.tick;
    if (dt < 0 || dt > tracerWindow) continue;
    const ageSec = dt / safeTickRate;
    let playerId: string | null = null;
    let weaponItemDef: number | null = null;
    let silenced = false;
    let shotIndex: number | null = null;

    if (frames.length > 0) {
      const fIdx = Math.max(0, frameIndexAtTick(frames, tr.tick));
      let bestDistSq = TRACER_MATCH_EYE_DIST_SQ;
      let matchedFire: NonNullable<ReplayFrameRecord['weapon_fires']>[number] | null = null;
      // Check the frame at `tr.tick` and its immediate neighbor (weapon_fires can land on adjacent frame).
      const searchStart = Math.max(0, fIdx - 1);
      const searchEnd = Math.min(frames.length - 1, fIdx + 1);
      for (let i = searchStart; i <= searchEnd; i += 1) {
        const frame = frames[i]!;
        const fires = frame.weapon_fires;
        if (fires === undefined || fires.length === 0) continue;
        for (const wf of fires) {
          if (Math.abs(wf.tick - tr.tick) > 1) continue;
          const p = frame.players.find((pl) => pl.id === wf.player_id);
          if (p === undefined) continue;
          const eyeZ = p.position[2] + (p.motion?.eye_offset_z ?? STANDING_EYE_HEIGHT - CROUCH_EYE_DELTA * p.duck);
          const dx = p.position[0] - tr.start[0];
          const dy = p.position[1] - tr.start[1];
          const dz = eyeZ - tr.start[2];
          const d2 = dx * dx + dy * dy + dz * dz;
          if (d2 < bestDistSq) {
            bestDistSq = d2;
            matchedFire = wf;
          }
        }
      }
      if (matchedFire !== null) {
        playerId = matchedFire.player_id;
        weaponItemDef = matchedFire.weapon_item;
        silenced = matchedFire.silenced;
        // Count prior shots by this player+weapon across recent frames (~3s) for CS2 1-in-3 cadence.
        let count = 0;
        const cadenceStart = Math.max(0, fIdx - 32);
        for (let i = cadenceStart; i <= searchEnd; i += 1) {
          const fires = frames[i]!.weapon_fires;
          if (fires === undefined) continue;
          for (const wf of fires) {
            if (
              wf.player_id === matchedFire.player_id &&
              wf.weapon_item === matchedFire.weapon_item &&
              wf.tick < matchedFire.tick
            ) {
              count += 1;
            }
          }
        }
        shotIndex = count;
      }
    }

    tracers.push({
      start: [tr.start[0], tr.start[1], tr.start[2]],
      end: [tr.end[0], tr.end[1], tr.end[2]],
      alpha: Math.max(0, 1 - dt / tracerWindow),
      ageSec,
      playerId,
      weaponItemDef,
      silenced,
      shotIndex,
    });
  }
  return tracers;
}
