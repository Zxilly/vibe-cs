/**
 * What each replayed player wears and holds, and the weapons drawn for grenades in flight and the C4 on the ground.
 * No Three imports: the view collects these before the renderer loads.
 */
import { weaponAssetKey, type PlayerAssetNeeds, type WeaponNeed } from '../../data/playerAssets';
import type { ReplayFrameRecord, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';

/** The default agents of each side, which the game draws when a controller reports none. */
const SIDE_AGENT = { T: 5036, CT: 5037 } as const;

/** The agent's item definition index; null when neither the player nor its side names one. */
export function playerCharacter(player: ReplayPlayerRecord): number | null {
  return player.character ?? (player.side === null ? null : SIDE_AGENT[player.side]);
}

/** The weapon artifact a player holds, by `weaponAssetKey`; null for empty hands. */
export function playerWeaponKey(player: ReplayPlayerRecord): string | null {
  return player.weapon_item === null ? null : weaponAssetKey(player.weapon_item, player.weapon_paint);
}

/** `weapon_hegrenade`: the projectile classes the parser does not name. */
const HE_GRENADE = 44;
/**
 * The item a flying projectile is drawn as, by its kind. `inferno` is a molotov or an incendiary grenade, which the
 * flight record does not tell apart; both fly as the molotov.
 */
const GRENADE_ITEMS: Readonly<Record<string, number>> = { smoke: 45, flash: 43, he: HE_GRENADE, inferno: 46, decoy: 47 };

/** The weapon item a grenade in flight is drawn as, unskinned. */
export function grenadeItem(projectile: ReplayProjectileRecord): number {
  return GRENADE_ITEMS[projectile.kind] ?? HE_GRENADE;
}

/** `weapon_c4`, drawn where the bomb lies. */
export const C4_ITEM = 49;

/**
 * Every agent and weapon any frame shows, so that all of them are loaded before the first frame is presented: what
 * players hold, the grenades in flight and the C4 when the replay has a bomb.
 */
export function playerAssetNeeds(frames: readonly ReplayFrameRecord[]): PlayerAssetNeeds {
  const characters = new Set<number>();
  const weapons = new Map<string, WeaponNeed>();
  const need = (item: number, paint: WeaponNeed['paint']) => {
    const key = weaponAssetKey(item, paint);
    if (!weapons.has(key)) weapons.set(key, { item, paint });
  };
  for (const frame of frames) {
    for (const player of frame.players) {
      const character = playerCharacter(player);
      if (character !== null) characters.add(character);
      if (player.weapon_item !== null) need(player.weapon_item, player.weapon_paint);
    }
    for (const projectile of frame.projectiles) if (projectile.phase === 'flying') need(grenadeItem(projectile), null);
    if (frame.bomb !== null) need(C4_ITEM, null);
  }
  return { characters, weapons: [...weapons.values()] };
}
