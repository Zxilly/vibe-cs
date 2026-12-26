import type { InventoryItem } from 'cs2parser/browser';
import { category, itemKey } from '../renderer/itemKey.ts';
import type { HudItem, SandboxFrame, SandboxPlayer } from '../types/sandbox';
import type { FrameTimeline } from './FrameTimeline';

function weaponSlot(key: string) {
  if (key === 'taser') return 3;
  if (key === 'healthshot') return 6;
  switch (category(key)) {
    case 'pistol': return 2;
    case 'knife': return 3;
    case 'throwable': return 4;
    case 'c4': return 5;
    case undefined: return undefined;
    default: return 1;
  }
}

type Carried = Pick<InventoryItem, 'name' | 'defindex' | 'quantity'>;

// Inventory snapshots are taken at tick rate. Keep one immutable loadout
// until the items or their stack sizes change, even when switching weapons.
export class HudLoadouts {
  private readonly previous = new Map<number, { items: Carried[]; loadout: HudItem[] }>();

  read(slot: number, items: readonly Carried[]) {
    const prev = this.previous.get(slot);
    if (prev && prev.items.length === items.length && prev.items.every((old, i) =>
      old.defindex === items[i].defindex && old.quantity === items[i].quantity && old.name === items[i].name)) {
      return prev.loadout;
    }
    const loadout: HudItem[] = [];
    for (const item of items) {
      const key = itemKey(item.name, item.defindex);
      const index = weaponSlot(key);
      if (index && item.quantity > 0) loadout.push({ key, slot: index, quantity: item.quantity });
    }
    loadout.sort((a, b) => a.slot - b.slot);
    this.previous.set(slot, {
      items: items.map(({ name, defindex, quantity }) => ({ name, defindex, quantity })), loadout,
    });
    return loadout;
  }
}

export function originalOwner(high: unknown, low: unknown) {
  if (typeof high !== 'number' || typeof low !== 'number' || !high || !low) return;
  return (BigInt(high >>> 0) << 32n | BigInt(low >>> 0)).toString();
}

// The demo's networked attribute 6 is the paint kit, independent of ownership.
export function readPaintKit(attributes: unknown, fallback: unknown): number | undefined {
  const paint = Array.isArray(attributes)
    ? attributes.find(attr => attr?.m_iAttributeDefinitionIndex === 6)?.m_iRawValue32
    : undefined;
  const value = paint ?? fallback;
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0 ? value : undefined;
}

// Recompute from recent demo samples so a seek, pause or player switch never
// replays a hit from the previous camera or starts a wall-clock animation.
export function hudFeedback(timeline: FrameTimeline, frame: SandboxFrame, player: SandboxPlayer) {
  const now = frame.matchTimeSec;
  let previous: SandboxPlayer | undefined;
  let damage = 0, kill = 0;
  let cash: { from: number; progress: number } | undefined;
  timeline.forEachBetween(now - .55, now, sample => {
    const current = sample.score.roundNumber === frame.score.roundNumber
      ? sample.players.find(p => p.id === player.id && p.alive) : undefined;
    if (!current) {
      damage = kill = 0;
      cash = undefined;
    } else if (previous) {
      const age = now - sample.matchTimeSec;
      if (current.health < previous.health) damage = Math.max(0, 1 - age / .48);
      if ((current.roundKills ?? 0) > (previous.roundKills ?? 0)) kill = Math.min(1, Math.max(0, (.52 - age) / .16));
      if (current.money !== previous.money && age < .5) cash = { from: previous.money, progress: age / .5 };
    }
    previous = current;
  });
  return { damage, kill, cash };
}
