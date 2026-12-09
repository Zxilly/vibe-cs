import type { ReplayDeathEvent } from '../../../shared/desktop/generated/ReplayDeathEvent';
import type { ReplayHurtEvent } from '../../../shared/desktop/generated/ReplayHurtEvent';
import type { ReplayInventoryItem } from '../../../shared/desktop/generated/ReplayInventoryItem';
import type { ReplaySmokeKeyframe } from '../../../shared/desktop/generated/ReplaySmokeKeyframe';
import type {
  NativeCharmState,
  NativePaintState,
  NativeStickerState,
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
  const safeRate = Math.max(1, tickRate);
  // Matches `smokeField.ts`: CS2 smoke journal keyframes advance at 10 Hz from `curr.tick`.
  const mix = Math.max(0, Math.min(1, ((tick - curr.tick) * SMOKE_JOURNAL_HZ) / safeRate));
  return {
    smokeField: toByteArray(curr.cells),
    prevSmokeField: toByteArray(prev.cells),
    smokeFieldMix: mix,
  };
}

export function isHurtEvent(v: unknown): v is ReplayHurtEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'damage' in v && 'tick' in v;
}

export function isDeathEvent(v: unknown): v is ReplayDeathEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'headshot' in v && 'tick' in v && !('damage' in v);
}
