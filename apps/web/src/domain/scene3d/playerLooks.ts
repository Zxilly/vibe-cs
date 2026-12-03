/**
 * What each replayed player wears and holds, and the weapons drawn for grenades in flight and the C4 on the ground.
 * No Three imports: the view collects these before the renderer loads.
 */
import { agentAssetKey, weaponAssetKey, type AgentAssetKey, type AgentNeed, type PlayerAssetNeeds, type PlayerAssets,
  type WeaponDecorations, type WeaponNeed } from '../../data/playerAssets';
import type { PlayerModelRole } from '../../data/playerAssetBinary';
import type { ReplayInventoryItem } from '../../shared/desktop/generated/ReplayInventoryItem';
import type { ReplayPaint, ReplayFrameRecord, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { utilityLook } from './utilityLook';

/** The default agents of each side, which the game draws when a controller reports none. */
const SIDE_AGENT = { T: 5036, CT: 5037 } as const;
type Inventory = NonNullable<ReplayPlayerRecord['inventory']>;
type Paint = ReplayPlayerRecord['weapon_paint'];

// The first-person request selects the full-resolution texture tier. Held,
// holstered and dropped cosmetics all use that same artifact and query key.
function weaponRole(paint: Paint, decorations: WeaponDecorations | undefined, requested: PlayerModelRole): PlayerModelRole {
  return (paint !== null && paint.kit !== 0) || decorations !== undefined ? 'firstperson' : requested;
}

// ARPL shares immutable inventories and paints across the samples of a look.
const agentKeys = { thirdperson: new WeakMap<Inventory, Map<number, AgentAssetKey>>(), firstperson: new WeakMap<Inventory, Map<number, AgentAssetKey>>() };
const activeKeys = { thirdperson: new WeakMap<Inventory, Map<number, Map<Paint, string>>>(),
  firstperson: new WeakMap<Inventory, Map<number, Map<Paint, string>>>() };
const mountedKeys = new WeakMap<ReplayInventoryItem, string>();

/** The agent's item definition index; null when neither the player nor its side names one. */
export function playerCharacter(player: ReplayPlayerRecord): number | null {
  return player.character ?? (player.side === null ? null : SIDE_AGENT[player.side]);
}

function playerAgent(character: number, inventory?: Inventory, role: PlayerModelRole = 'thirdperson'): AgentNeed {
  const item = inventory?.glove;
  const meshGroupMask = role === 'thirdperson' ? inventory?.mesh_group_mask ?? null : null;
  return { character, meshGroupMask, glove: item == null ? null : { item: item.item, paint: inventoryItemPaint(item) },
    ...(role === 'firstperson' ? { role } : {}) };
}

export function playerAgentKey(player: ReplayPlayerRecord, role: PlayerModelRole = 'thirdperson'): AgentAssetKey | null {
  const character = playerCharacter(player);
  const { inventory } = player;
  if (character === null) return null;
  if (inventory === undefined) return role === 'thirdperson' ? character : agentAssetKey(playerAgent(character, undefined, role));
  let keys = agentKeys[role].get(inventory);
  if (keys === undefined) {
    keys = new Map();
    agentKeys[role].set(inventory, keys);
  }
  let key = keys.get(character);
  if (key === undefined) {
    key = agentAssetKey(playerAgent(character, inventory, role));
    keys.set(character, key);
  }
  return key;
}

/** The weapon artifact a player holds, by `weaponAssetKey`; null for empty hands. */
export function playerWeaponKey(player: ReplayPlayerRecord, role: PlayerModelRole = 'thirdperson'): string | null {
  const { weapon_item: item, weapon_paint: paint, inventory } = player;
  if (item === null) return null;
  if (inventory === undefined) return weaponAssetKey(item, paint, undefined, weaponRole(paint, undefined, role));
  let items = activeKeys[role].get(inventory);
  if (items === undefined) {
    items = new Map();
    activeKeys[role].set(inventory, items);
  }
  let paints = items.get(item);
  if (paints === undefined) {
    paints = new Map();
    items.set(item, paints);
  }
  let key = paints.get(paint);
  if (key === undefined) {
    const active = activeInventoryItem(player);
    const finish = activeWeaponPaint(paint, active);
    const decorations = itemDecorations(active);
    key = weaponAssetKey(item, finish, decorations, weaponRole(finish, decorations, role));
    paints.set(paint, key);
  }
  return key;
}

export function activeInventoryItem(player: ReplayPlayerRecord): ReplayInventoryItem | undefined {
  const items = player.inventory?.weapons;
  if (items === undefined) return undefined;
  return items.find((item) => item.active && item.item === player.weapon_item);
}

function activeWeaponPaint(paint: Paint, active: ReplayInventoryItem | undefined): Paint {
  return paint ?? (active === undefined ? null : inventoryItemPaint(active));
}

/** Request the selected in-eye appearance and optionally prefetch the next equip. */
export function viewmodelAssetNeeds(player: ReplayPlayerRecord, next?: ReplayPlayerRecord): PlayerAssetNeeds {
  const appearances: AgentNeed[] = [];
  const weapons: WeaponNeed[] = [];
  for (const subject of next === undefined ? [player] : [player, next]) {
    const character = playerCharacter(subject);
    if (character !== null) appearances.push(playerAgent(character, subject.inventory, 'firstperson'));
    if (subject.weapon_item !== null) {
      const active = activeInventoryItem(subject);
      const decorations = itemDecorations(active);
      weapons.push({ item: subject.weapon_item, paint: activeWeaponPaint(subject.weapon_paint, active), role: 'firstperson',
        ...(decorations === undefined ? {} : { decorations }) });
    }
  }
  return { characters: [], appearances, weapons };
}

export type ViewmodelAppearanceStatus =
  | { readonly state: 'ready' | 'pending' }
  | { readonly state: 'stock' | 'unavailable'; readonly errors: readonly unknown[] };

/** Resolve the selected look from the same keys as the renderer. An empty hand requires only the arms. */
export function viewmodelAppearanceStatus(assets: PlayerAssets, player: ReplayPlayerRecord): ViewmodelAppearanceStatus {
  if (!assets.settled) return { state: 'pending' };
  const agentKey = playerAgentKey(player, 'firstperson');
  const weaponKey = playerWeaponKey(player, 'firstperson');
  const arms = agentKey === null ? null : assets.agents.get(agentKey);
  const weapon = weaponKey === null ? null : assets.weapons.get(weaponKey);
  const agentFailure = agentKey === null ? undefined : assets.povDiagnostics.get(agentKey);
  const weaponFailure = weaponKey === null ? undefined : assets.povDiagnostics.get(weaponKey);
  if (assets.unavailable || arms === null || (weaponKey !== null && weapon === null)) {
    return { state: 'unavailable', errors: [agentFailure?.error, weaponFailure?.error, weaponFailure?.stock?.error] };
  }
  if (arms === undefined || weapon === undefined) return { state: 'pending' };
  return weaponFailure === undefined ? { state: 'ready' } : { state: 'stock', errors: [weaponFailure.error] };
}

const attributeBuffer = new DataView(new ArrayBuffer(4));

export const STAT_TRAK_COUNT_ATTRIBUTE = 80;

export function inventoryItemPaint(item: ReplayInventoryItem): ReplayPaint | null {
  const read = (id: number) => {
    const raw = item.attributes.find(([definition]) => definition === id)?.[1];
    if (raw === undefined) return null;
    attributeBuffer.setUint32(0, raw, true);
    return attributeBuffer.getFloat32(0, true);
  };
  const kit = read(6);
  const seed = read(7) ?? 0;
  const wear = read(8);
  if (kit === null || !Number.isInteger(kit) || kit <= 0 || !Number.isFinite(seed)
    || wear === null || !(wear >= 0 && wear <= 1)) return null;
  return { kit, seed: Math.max(0, Math.floor(seed)), wear };
}

/** Definitions are assigned by items_game. Integer attributes retain their bit pattern. */
function itemDecorations(item: ReplayInventoryItem | undefined): WeaponDecorations | undefined {
  if (item === undefined) return undefined;
  const raw = new Map(item.attributes);
  const stickers = Array.from({ length: 5 }, (_, slot): WeaponDecorations['stickers'][number] => {
    const definition = 113 + slot * 4;
    const id = raw.get(definition);
    if (!id) return null;
    return [id, raw.get(290 + slot) ?? 0, raw.get(278 + slot * 2) ?? 0,
      raw.get(279 + slot * 2) ?? 0, raw.get(definition + 2) ?? 0,
      raw.get(definition + 3) ?? 0, raw.get(definition + 1) ?? 0];
  });
  const id = raw.get(299);
  const charm = id ? [id, raw.get(300) ?? 0, raw.get(301) ?? 0, raw.get(302) ?? 0] as const : null;
  const stattrak = raw.has(STAT_TRAK_COUNT_ATTRIBUTE);
  const name_tag = item.name !== null;
  return !stattrak && !name_tag && charm === null && stickers.every((sticker) => sticker === null)
    ? undefined : { stickers, charm, stattrak, name_tag };
}

export function inventoryWeaponKey(item: ReplayInventoryItem): string {
  let key = mountedKeys.get(item);
  if (key === undefined) {
    const paint = inventoryItemPaint(item);
    const decorations = itemDecorations(item);
    key = weaponAssetKey(item.item, paint, decorations, weaponRole(paint, decorations, 'thirdperson'));
    mountedKeys.set(item, key);
  }
  return key;
}

/** `weapon_hegrenade`: the projectile classes the parser does not name. */
const HE_GRENADE = 44;
/**
 * The item a flying projectile is drawn as, by its recorded kind.
 */
const GRENADE_ITEMS: Readonly<Record<string, number>> = { smoke: 45, flash: 43, he: HE_GRENADE, molotov: 46, incendiary: 48, decoy: 47 };

/** The weapon item a grenade in flight is drawn as, unskinned. */
export function grenadeItem(projectile: ReplayProjectileRecord): number {
  return GRENADE_ITEMS[projectile.kind] ?? HE_GRENADE;
}

/** `weapon_c4`, drawn where the bomb lies. */
export const C4_ITEM = 49;

/** Every drawable agent, held or mounted weapon, flying grenade and planted bomb in the replay. */
export function playerAssetNeeds(frames: readonly ReplayFrameRecord[]): PlayerAssetNeeds & { readonly utilitySprites: boolean; readonly smokeLighting: boolean } {
  let utilitySprites = false;
  let smokeLighting = false;
  const characters = new Set<number>();
  const appearances = new Map<AgentAssetKey, AgentNeed>();
  const weapons = new Map<string, WeaponNeed>();
  const inventories = new Map<Inventory | undefined, { characters: Set<number>; held: Map<number, Set<Paint>> }>();
  const need = (item: number, paint: WeaponNeed['paint'], decorations?: WeaponDecorations) => {
    const role = weaponRole(paint, decorations, 'thirdperson');
    const key = weaponAssetKey(item, paint, decorations, role);
    if (!weapons.has(key)) weapons.set(key, { item, paint, ...(decorations === undefined ? {} : { decorations }),
      ...(role === 'firstperson' ? { role } : {}) });
  };
  for (const frame of frames) {
    for (const player of frame.players) {
      const inventory = player.inventory;
      let seen = inventories.get(inventory);
      const first = seen === undefined;
      if (seen === undefined) {
        seen = { characters: new Set(), held: new Map() };
        inventories.set(inventory, seen);
      }
      const character = playerCharacter(player);
      if (character !== null && !seen.characters.has(character)) {
        seen.characters.add(character);
        if (inventory === undefined) characters.add(character);
        else {
          const agent = playerAgent(character, inventory);
          const key = agentAssetKey(agent);
          if (typeof key === 'number') characters.add(key);
          else if (!appearances.has(key)) appearances.set(key, agent);
        }
      }
      const { weapon_item: item, weapon_paint: paint } = player;
      if (item !== null) {
        let paints = seen.held.get(item);
        if (paints === undefined) {
          paints = new Set();
          seen.held.set(item, paints);
        }
        if (!paints.has(paint)) {
          paints.add(paint);
          const active = activeInventoryItem(player);
          need(item, activeWeaponPaint(paint, active), itemDecorations(active));
        }
      }
      if (first && inventory !== undefined) {
        for (const entry of inventory.weapons) if (!entry.active) need(entry.item, inventoryItemPaint(entry), itemDecorations(entry));
      }
    }
    for (const projectile of frame.projectiles) {
      if (projectile.phase === 'flying') need(grenadeItem(projectile), null);
      else if (!smokeLighting) {
        const effect = utilityLook(projectile.kind);
        smokeLighting = effect === 'smoke' && projectile.smoke_field !== undefined;
        utilitySprites ||= smokeLighting || effect === 'fire' || effect === 'he';
      }
    }
    if (frame.bomb !== null) need(C4_ITEM, null);
  }
  return { characters, appearances: [...appearances.values()], weapons: [...weapons.values()], utilitySprites, smokeLighting };
}
