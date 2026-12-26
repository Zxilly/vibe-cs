import type { InventoryItem } from 'cs2parser/browser';
import { category, itemKey } from '../renderer/itemKey.ts';
import type { HudItem } from '../types/sandbox';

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
