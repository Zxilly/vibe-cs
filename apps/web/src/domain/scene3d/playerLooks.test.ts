import { expect, it } from 'vitest';

import { readPlayerKit, readSkinnedModel } from '../../data/playerAssetBinary';
import { weaponAssetKey, type PlayerAssets } from '../../data/playerAssets';
import { mockAgentModel, mockPlayerKit, mockWeaponModel } from '../../dev/mockPlayerAssets';
import type { ReplayFrameRecord, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { inventoryWeaponKey, playerAgentKey, playerAssetNeeds, playerCharacter, playerWeaponKey, viewmodelAppearanceStatus, viewmodelAssetNeeds } from './playerLooks';

const base: ReplayPlayerRecord = { id: 'a', name: 'a', team: 'A', position: [0, 0, 0], yaw: 0, pitch: 0, health: 100, armor: 100, alive: true,
  weapon: '', input: null, side: null, character: null, duck: 0, weapon_item: null, weapon_paint: null };
const frame = (tick: number, players: Partial<ReplayPlayerRecord>[]): ReplayFrameRecord =>
  ({ tick, projectiles: [], bomb: null, players: players.map((changes) => ({ ...base, ...changes })) });

it('wears the reported agent, else the side default, else none', () => {
  expect(playerCharacter({ ...base, character: 5100, side: 'T' })).toBe(5100);
  expect(playerCharacter({ ...base, side: 'T' })).toBe(5036);
  expect(playerCharacter({ ...base, side: 'CT' })).toBe(5037);
  expect(playerCharacter(base)).toBeNull();
});

it('collects every agent and weapon artifact of every frame once, dead players included', () => {
  const needs = playerAssetNeeds([
    frame(0, [{ side: 'T', weapon_item: 7, weapon_paint: { kit: 724, seed: 1, wear: 0.121 } }, { side: 'CT', weapon_item: 7, alive: false }]),
    frame(16, [{ side: 'CT', character: 5100, weapon_item: 7, weapon_paint: { kit: 724, seed: 1, wear: 0.119 } }, { weapon_item: null }]),
  ]);
  expect([...needs.characters].toSorted((a, b) => a - b)).toEqual([5036, 5037, 5100]);
  // Wear is built in hundredths: both paints are one artifact.
  expect([...needs.weapons]).toEqual([{ item: 7, paint: { kit: 724, seed: 1, wear: 0.121 }, role: 'firstperson' }, { item: 7, paint: null }]);
});

it('collects the weapons of grenades in flight and the C4 only when the replay has them', () => {
  const grenade = (kind: string, phase: ReplayProjectileRecord['phase'] = 'flying'): ReplayProjectileRecord => ({ id: kind, kind, owner_id: null,
    phase, start_tick: 0, end_tick: 16, position: [0, 0, 0], active: true, radius: null, masks_vision: false, flames: [] });
  expect([...playerAssetNeeds([{ ...frame(0, []), projectiles: [grenade('smoke', 'effect')] }]).weapons]).toEqual([]);
  const needs = playerAssetNeeds([
    { ...frame(0, [{ weapon_item: 44 }]), projectiles: [grenade('smoke'), grenade('molotov'), grenade('incendiary'), grenade('decoy', 'effect')] },
    { ...frame(16, []), projectiles: [grenade('flash'), grenade('he'), grenade('grenade'), grenade('decoy')],
      bomb: { position: [0, 0, 0], state: 'planted', carrier_id: null } },
  ]);
  // A held HE grenade and one in flight are one artifact; an unnamed projectile flies as an HE grenade.
  expect([...needs.weapons]).toEqual([44, 45, 46, 48, 43, 47, 49].map((item) => ({ item, paint: null })));
});

it('keeps model appearance needs reusable when the viewport renders again', () => {
  const needs = playerAssetNeeds([frame(0, [{ side: 'CT', inventory: {
    weapons: [], glove: { item: 5030, active: false, attributes: [], name: null }, mesh_group_mask: '2',
  } }])]);
  const first = [...needs.appearances!];
  expect(first).toEqual([{ character: 5037, meshGroupMask: '2', glove: { item: 5030, paint: null } }]);
  expect([...needs.appearances!]).toEqual(first);
});

it('reuses a shared inventory without merging different active paints or agents', () => {
  const inventory = { weapons: [{ item: 42, active: false, attributes: [], name: null }], glove: null, mesh_group_mask: '2' };
  const first = { kit: 100, seed: 4, wear: 0.1 };
  const second = { kit: 101, seed: 4, wear: 0.1 };
  const needs = playerAssetNeeds([
    frame(0, [{ side: 'T', inventory, weapon_item: 7, weapon_paint: first }]),
    frame(4, [{ side: 'CT', inventory, weapon_item: 7, weapon_paint: second }]),
    frame(8, [{ side: 'T', inventory, weapon_item: 7, weapon_paint: first }]),
  ]);
  expect([...needs.appearances!].map(({ character }) => character)).toEqual([5036, 5037]);
  expect(needs.weapons).toEqual([{ item: 7, paint: first, role: 'firstperson' }, { item: 42, paint: null }, { item: 7, paint: second, role: 'firstperson' }]);
});

it('requests one native appearance for the same held, in-eye, holstered or death-dropped weapon', () => {
  const item = { item: 7, active: true, name: null, attributes: [
    [6, 1127481344], [7, 1143341056], [8, 1041035318], [113, 5203], [299, 10],
  ] as [number, number][] };
  const inventory = { weapons: [item], mesh_group_mask: '2', glove: {
    item: 5034, active: false, name: null, attributes: [[6, 1176290304], [7, 1143627749], [8, 1045154525]] as [number, number][],
  } };
  // An active entity may carry only inventory attributes at this sample.
  const player = { ...base, character: 5100, weapon_item: 7, inventory };
  const held = playerWeaponKey(player);
  const requests = playerAssetNeeds([
    frame(0, [player]),
    frame(2, [{ ...player, alive: false }]),
    frame(4, [{ ...player, weapon_item: null, inventory: { ...inventory, weapons: [{ ...item, active: false }] } }]),
  ]);
  expect(held).toMatch(/^firstperson\/7:180:664:0\.14\//u);
  expect(playerWeaponKey(player, 'firstperson')).toBe(held);
  expect(inventoryWeaponKey(item)).toBe(held);
  expect(playerAgentKey(player)).toBe('5100/2/5034:10033:681:0.2');
  expect([...requests.appearances!]).toHaveLength(1);
  expect(requests.weapons).toHaveLength(1);
  expect([...requests.weapons][0]).toEqual([...viewmodelAssetNeeds(player).weapons][0]);
  const [need] = [...requests.weapons];
  expect(weaponAssetKey(need!.item, need!.paint, need!.decorations, need!.role)).toBe(held);
  expect(playerWeaponKey({ ...player, weapon_item: 9 })).toBe('9');
});

it('distinguishes an empty hand, pending stock, a resolved fallback and a failed POV appearance', () => {
  const player = { ...base, side: 'T' as const, weapon_item: 7, weapon_paint: { kit: 44, seed: 1, wear: 0.2 } };
  const agentKey = playerAgentKey(player, 'firstperson')!;
  const weaponKey = playerWeaponKey(player, 'firstperson')!;
  const arms = readSkinnedModel(mockAgentModel(5036, 'firstperson'), 'agent', 'firstperson');
  const stock = readSkinnedModel(mockWeaponModel(7, 'firstperson'), 'weapon', 'firstperson');
  const error = new Error('invalid skin');
  const assets: PlayerAssets = {
    settled: true, unavailable: false, kit: readPlayerKit(mockPlayerKit()),
    agents: new Map([[agentKey, arms]]), weapons: new Map(), povDiagnostics: new Map([[weaponKey, { error }]]),
  };
  expect(viewmodelAppearanceStatus(assets, { ...player, weapon_item: null }).state).toBe('ready');
  expect(viewmodelAppearanceStatus(assets, player).state).toBe('pending');
  expect(viewmodelAppearanceStatus({ ...assets, weapons: new Map([[weaponKey, stock]]) }, player))
    .toEqual({ state: 'stock', errors: [error] });
  expect(viewmodelAppearanceStatus({ ...assets, weapons: new Map([[weaponKey, null]]) }, player).state).toBe('unavailable');
  expect(viewmodelAppearanceStatus({ ...assets, agents: new Map([[agentKey, null]]) }, player).state).toBe('unavailable');
});
