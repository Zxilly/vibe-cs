import type { InventoryItem } from 'cs2parser/browser';
import type { SandboxCharm, SandboxItemPaint, SandboxSticker } from '../types/sandbox';

type Properties = Record<string, unknown>;
type Attribute = { m_iAttributeDefinitionIndex: number; m_iRawValue32: number };
type Appearance = SandboxItemPaint & { stickers?: SandboxSticker[]; charm?: SandboxCharm };

// cs2parser exposes m_iRawValue32 as a float. Paint parameters are floats
// but sticker IDs and anchor indices are unsigned integers in those same bits.
const float = new Float32Array(1);
const bits = new Uint32Array(float.buffer);

function uint(value: number) {
  float[0] = value;
  return bits[0];
}

function unit(value: number) {
  return Math.max(0, Math.min(1, value));
}

function stickers(attrs: Map<number, number>) {
  let result: SandboxSticker[] | undefined;
  for (let slot = 0; slot < 5; slot++) {
    const base = 113 + slot * 4;
    const id = uint(attrs.get(base) ?? 0);
    if (!id) continue;
    const anchor = attrs.get(290 + slot);
    const scale = attrs.get(base + 2) ?? 1;
    (result ??= []).push({
      slot, id, schemaSlot: anchor === undefined ? slot : uint(anchor),
      wear: unit(attrs.get(base + 1) ?? 0),
      scale: scale > 0 ? scale : 1,
      rotation: attrs.get(base + 3) ?? 0,
      offsetX: attrs.get(278 + slot * 2) ?? 0,
      offsetY: attrs.get(279 + slot * 2) ?? 0,
    });
  }
  return result;
}

export function itemDefinition(value: unknown) {
  if (typeof value === 'number' && Number.isInteger(value) && value > 0 && value < 65535) return value;
}

type Snapshot = {
  look: Appearance;
  values: number[];
  kit: unknown;
  seed: unknown;
  wear: unknown;
};

function unchanged(entries: Attribute[], values: number[]) {
  if (values.length !== 2 * entries.length) return false;
  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i];
    if (entry?.m_iAttributeDefinitionIndex !== values[2 * i] || entry?.m_iRawValue32 !== values[2 * i + 1]) return false;
  }
  return true;
}

export class ItemLooks {
  // Entity properties and even their attribute entries can mutate in place.
  // Keep immutable values in each batch of frames, never a parser array.
  private readonly cache = new WeakMap<Properties, Snapshot>();

  weapon(props: Properties, item: Pick<InventoryItem, 'className' | 'defindex'>) {
    const name = item.className;
    return this.read(props, item.defindex,
      props[`${name}.m_AttributeManager.m_Item.m_NetworkedDynamicAttributes.m_Attributes`],
      props[`${name}.m_nFallbackPaintKit`], props[`${name}.m_nFallbackSeed`], props[`${name}.m_flFallbackWear`]);
  }

  gloves(pawn: Properties): SandboxItemPaint | undefined {
    const def = itemDefinition(pawn['CCSPlayerPawn.m_EconGloves.m_iItemDefinitionIndex']);
    if (def) return this.read(pawn, def, pawn['CCSPlayerPawn.m_EconGloves.m_NetworkedDynamicAttributes.m_Attributes']);
  }

  private read(props: Properties, defIndex: number, input: unknown, kit?: unknown, seed?: unknown, wear?: unknown) {
    const entries: Attribute[] = Array.isArray(input) ? input : [];
    const old = this.cache.get(props);
    if (old && old.look.defIndex === defIndex && old.kit === kit && old.seed === seed && old.wear === wear &&
        unchanged(entries, old.values)) {
      return old.look;
    }
    const attrs = new Map<number, number>();
    const values: number[] = [];
    for (const a of entries) {
      if (!Number.isFinite(a?.m_iRawValue32)) continue;
      values.push(a.m_iAttributeDefinitionIndex, a.m_iRawValue32);
      attrs.set(a.m_iAttributeDefinitionIndex, a.m_iRawValue32);
    }
    const look: Appearance = { defIndex };
    const paint = attrs.get(6) ?? kit;
    if (typeof paint === 'number' && Number.isSafeInteger(paint) && paint > 0) {
      look.paintKit = paint;
      const pattern = attrs.get(7) ?? seed;
      const abrasion = attrs.get(8) ?? wear;
      // Native replay consumes the integer part of each recorded pattern seed.
      if (typeof pattern === 'number' && pattern >= 0 && pattern <= 10000) look.seed = Math.floor(pattern);
      if (typeof abrasion === 'number' && Number.isFinite(abrasion)) look.wear = unit(abrasion);
    }
    const decals = stickers(attrs);
    if (decals) look.stickers = decals;
    const charm = uint(attrs.get(299) ?? 0);
    if (charm) {
      look.charm = { id: charm, seed: uint(attrs.get(306) ?? 0) };
      const sticker = uint(attrs.get(321) ?? 0);
      if (sticker) look.charm.stickerId = sticker;
      const x = attrs.get(300), y = attrs.get(301), z = attrs.get(302);
      if (x !== undefined && y !== undefined && z !== undefined) look.charm.anchor = [x, y, z];
    }
    this.cache.set(props, { look, values, kit, seed, wear });
    return look;
  }
}
