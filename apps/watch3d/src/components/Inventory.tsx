import { useLingui } from '@lingui/react/macro';
import { Wrench } from 'lucide-react';
import { itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import type { HudItem, SandboxPlayer } from '../types/sandbox';
import { ItemIcon } from './ItemIcon';

export function Inventory({ player }: { player: SandboxPlayer }) {
  const { t } = useLingui();
  if (!player.alive || !player.loadout?.length) return null;
  const { activeWeapon, weaponDefIndex, weaponOwner: owner } = player;
  const active = itemKey(activeWeapon, weaponDefIndex);
  const perSlot: Record<number, HudItem[]> = {};
  for (const item of player.loadout) (perSlot[item.slot] ??= []).push(item);
  return <aside className="pov-inventory" aria-label={t`装备`}>
    {Object.entries(perSlot).map(([slot, items]) => {
      const selected = items.some(item => item.key === active);
      return <div key={slot} className="pov-slot" data-slot={slot}>
        <small>{slot}</small>
        {items.map(({ key, quantity }) =>
          <span key={key} data-active={key === active || undefined} aria-label={weaponName(key)}>
            <ItemIcon item={key} />{quantity > 1 && <b>×{quantity}</b>}
          </span>)}
        {selected && <div className="pov-item-title">
          {owner && t`${owner} 的` + ' '}{weaponName(active)}
        </div>}
      </div>;
    })}
    {player.hasDefuser && <Wrench className="pov-kit-icon" aria-label={t`拆弹器`} />}
  </aside>;
}
