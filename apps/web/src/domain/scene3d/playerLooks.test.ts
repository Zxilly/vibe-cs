import { expect, it } from 'vitest';

import type { ReplayFrameRecord, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { playerAssetNeeds, playerCharacter } from './playerLooks';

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
  expect([...needs.characters].sort()).toEqual([5036, 5037, 5100]);
  // Wear is built in hundredths: both paints are one artifact.
  expect([...needs.weapons]).toEqual([{ item: 7, paint: { kit: 724, seed: 1, wear: 0.121 } }, { item: 7, paint: null }]);
});

it('collects the weapons of grenades in flight and the C4 only when the replay has them', () => {
  const grenade = (kind: string, phase: ReplayProjectileRecord['phase'] = 'flying'): ReplayProjectileRecord => ({ id: kind, kind, owner_id: null,
    phase, start_tick: 0, end_tick: 16, position: [0, 0, 0], active: true, radius: null, masks_vision: false, flames: [] });
  expect([...playerAssetNeeds([{ ...frame(0, []), projectiles: [grenade('smoke', 'effect')] }]).weapons]).toEqual([]);
  const needs = playerAssetNeeds([
    { ...frame(0, [{ weapon_item: 44 }]), projectiles: [grenade('smoke'), grenade('inferno'), grenade('decoy', 'effect')] },
    { ...frame(16, []), projectiles: [grenade('flash'), grenade('he'), grenade('grenade'), grenade('decoy')],
      bomb: { position: [0, 0, 0], state: 'planted', carrier_id: null } },
  ]);
  // A held HE grenade and one in flight are one artifact; an unnamed projectile flies as an HE grenade.
  expect([...needs.weapons]).toEqual([44, 45, 46, 43, 47, 49].map((item) => ({ item, paint: null })));
});
