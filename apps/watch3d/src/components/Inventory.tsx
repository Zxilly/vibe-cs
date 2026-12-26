import { useLingui } from '@lingui/react/macro';
import { itemKey } from '../renderer/itemKey';
import { weaponName } from '../renderer/weaponName';
import type { HudItem, SandboxPlayer } from '../types/sandbox';
import { ItemIcon } from './ItemIcon';

const utilityOrder = ['decoy', 'molotov', 'incgrenade', 'smokegrenade', 'flashbang', 'hegrenade'];

export function Inventory({ player, finish }: { player: SandboxPlayer; finish?: string }) {
  const { t } = useLingui();
  if (!player.alive || !player.loadout?.length) return null;
  const { activeWeapon, weaponDefIndex, weaponOwner: owner } = player;
  const active = itemKey(activeWeapon, weaponDefIndex);
  // Keep the utility row even when empty. Throwing the last grenade must not
  // shift the weapon silhouettes down one slot.
  const perSlot: Record<number, HudItem[]> = { 4: [] };
  for (const item of player.loadout) (perSlot[item.slot] ??= []).push(item);
  perSlot[4].sort((a, b) => utilityOrder.indexOf(a.key) - utilityOrder.indexOf(b.key));
  return <aside className="pov-inventory" aria-label={t`装备`}>
    {Object.entries(perSlot).map(([slot, items]) => {
      if (!items.length) return <div key={slot} className="pov-slot pov-utility-empty" aria-hidden="true" />;
      const selected = items.some(item => item.key === active);
      return <div key={slot} className="pov-slot" data-slot={slot}>
        <small>{slot}</small>
        {items.map(({ key, quantity }) =>
          <span key={key} data-active={key === active || undefined} aria-label={weaponName(key)}>
            <ItemIcon item={key} />{quantity > 1 && <b>×{quantity}</b>}
          </span>)}
        {selected && <div className="pov-item-title">
          {owner && t`${owner} 的` + ' '}{weaponName(active)}{finish && ' | ' + finish}
        </div>}
      </div>;
    })}
    {player.hasDefuser && <svg className="pov-kit-icon" viewBox="0 0 36 30" fill="currentColor" role="img" aria-label={t`拆弹器`}>
      <path d="m7 2 5 2 3 4 2 1-2 4-4-2-2-5ZM1 10l6 1 4 2 4-1 3 5-7 1-5-3Z" />
      <path fillRule="evenodd" d="M13 10c1-4 5-3 7-1l4-1 8-1 3 2-1 2-7 1-7 2-1 4 6 9-3 2-6-8-2-6Zm3 2a1.3 1.3 0 1 0 2.6 0 1.3 1.3 0 1 0-2.6 0Z" />
    </svg>}
  </aside>;
}
