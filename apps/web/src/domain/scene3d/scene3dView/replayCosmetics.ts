import type { ReplayFrameRecord } from '../../../shared/desktop/dto';
import type { ReplayDeathEvent } from '../../../shared/desktop/generated/ReplayDeathEvent';
import type { ReplayInventoryItem } from '../../../shared/desktop/generated/ReplayInventoryItem';
import type { ReplaySmokeKeyframe } from '../../../shared/desktop/generated/ReplaySmokeKeyframe';
import type {
  NativeCharmState,
  NativePaintState,
  NativeStickerState,
  NativeTracerState,
} from '../nativeScene3d';
import type { IndexedTrace } from './combatEventIndex';
import { partitionPoint, visitTickRange } from './tickRange';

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
  let charmSticker = 0;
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
      paintSeed = Number.isFinite(f) && f >= 0 && f <= 10_000 ? Math.floor(f) : raw;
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
    } else if (defIdx === 321) {
      charmSticker = raw >>> 0;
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
        ...(charmSticker === 0 ? {} : { stickerId: charmSticker }),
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

const serverTickOffsets = new WeakMap<readonly ReplayFrameRecord[], number | null>();

// ARPL pairs Demo ticks with net_Tick in the smoke journal. The map clock
// keeps advancing before and after that effect, including across seeks.
export function sampleServerTime(frames: readonly ReplayFrameRecord[], tick: number, tickRate: number): number | null {
  let offset = serverTickOffsets.get(frames);
  if (offset === undefined) {
    offset = null;
    for (const frame of frames) {
      const anchor = frame.projectiles.find((p) => p.smoke_field?.length)?.smoke_field?.[0];
      if (anchor === undefined) continue;
      offset = anchor.server_tick - anchor.tick;
      break;
    }
    serverTickOffsets.set(frames, offset);
  }
  return offset === null ? null : (tick + offset) / tickRate;
}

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
  const currIdx = Math.max(0, partitionPoint(keyframes, (frame) => frame.tick <= tick) - 1);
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

export function isDeathEvent(v: unknown): v is ReplayDeathEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'headshot' in v && 'tick' in v && !('damage' in v);
}

const TRACER_MAX_SECONDS = 0.12;

/** Samples the short lifetime over pre-attributed weapon discharges. */
export function buildActiveTracers(
  indexed: readonly IndexedTrace[],
  tick: number,
  safeTickRate: number,
): NativeTracerState[] {
  const tracers: NativeTracerState[] = [];
  const tracerWindow = safeTickRate * TRACER_MAX_SECONDS;
  visitTickRange(indexed, tick - tracerWindow, tick, (trace) => {
    const ageTicks = tick - trace.tick;
    tracers.push({
      start: trace.start,
      end: trace.end,
      alpha: Math.max(0, 1 - ageTicks / tracerWindow),
      ageSec: ageTicks / safeTickRate,
      playerId: trace.playerId,
      weaponItemDef: trace.weaponItemDef,
      silenced: trace.silenced,
      shotIndex: trace.shotIndex,
    });
  });
  return tracers;
}
