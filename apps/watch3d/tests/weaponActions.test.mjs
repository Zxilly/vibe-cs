import assert from 'node:assert/strict';
import test from 'node:test';
import { TeamNumber } from 'cs2parser/browser';
import { createFrameReader } from '../src/cstv/decodeFrames.ts';

function fixture(startTick) {
  let frame;
  const reader = createFrameReader(f => { frame = f; });
  const pawn = { isAlive: true, entity: { properties: {} } };
  const player = { steamId: 'test', userSlot: 4, teamNumber: TeamNumber.Terrorists, pawn, inventory: { items: [] } };
  Object.defineProperty(reader, 'playerControllers', { value: [player] });
  const offset = 12500;
  const time = tick => (offset + tick) / 64;
  let tick = startTick;
  return {
    player, reader,
    equip(className, name, defindex, handle) {
      player.inventory.activeItem = { className, entityId: 8, handle, name, defindex };
      reader.entities[8] = { properties: {} };
      return reader.entities[8].properties;
    },
    event(kind, extra = {}) { reader.gameEvents.emit(kind, { player, ...extra }); },
    next(variant, timestamp = tick, nextAttack) {
      if (variant != null) {
        const { className } = player.inventory.activeItem;
        const props = reader.entities[8].properties;
        props[`${className}.m_iWeaponGameplayAnimState`] = variant;
        props[`${className}.m_flWeaponGameplayAnimStateTimestamp`] = time(timestamp);
      }
      if (nextAttack != null) pawn.entity.properties['CCSPlayerPawn.CCSPlayer_WeaponServices.m_flNextAttack'] = time(nextAttack);
      reader.emit('net_Tick', { tick: offset + tick });
      reader.emit('tickend', tick++);
      return frame.players[0];
    },
  };
}

test('a new shot restarts recoil within one burst, including missing game events', () => {
  const { equip, event, next } = fixture(8971);
  const gun = equip('CWeaponM4A1', 'm4a1_silencer', 60, 100);
  gun['CWeaponM4A1.m_bSilencerOn'] = true;
  event('weapon_fire', { silenced: true });
  const first = next(100, 8970.5);
  assert.equal(first.silenced, true);
  assert.equal(first.weaponDefIndex, 60);
  assert.equal(first.weaponAction.kind, 'fire');
  assert.equal(first.weaponAction.startTick, 8971);
  for (let i = 0; i < 5; i++) assert.equal(next().weaponAction.startTick, 8971);
  const second = next(100);
  assert.equal(first.weaponAction.startTick, 8971);
  assert.equal(second.weaponAction.startTick, 8977);
  assert.equal(second.isShooting, true);
  for (let i = 0; i < 6; i++) assert.equal(next().isShooting, true);
  assert.equal(next().isShooting, false);
});

test('reload tracks the actual magazine insertion, attack unlock and interruption without changing history', () => {
  const { equip, next } = fixture(2001);
  const pistol = equip('CWeaponUSP', 'usp_silencer', 61, 100);
  pistol['CWeaponUSP.m_bInReload'] = true;
  const start = next(800, 2001, 2142).weaponAction;
  assert.equal(start.kind, 'reload');
  assert.equal(start.startTick, 2001);
  assert.equal(start.endTick, 2142);
  for (let tick = 2002; tick < 2059; tick++) next();
  const seated = next(801).weaponAction;
  assert.equal(seated.startTick, 2001);
  assert.equal(seated.insertTick, 2059);
  assert.equal(next(801).weaponAction.insertTick, 2059);
  assert.equal(start.insertTick, undefined);
  for (let tick = 2061; tick < 2073; tick++) next();
  equip('CKnife', 'knife', 515, 101);
  const knife = next(11, 2073, 2137);
  assert.equal(knife.weaponDefIndex, 515);
  assert.equal(knife.weaponAction.kind, 'draw');
  assert.equal(knife.weaponAction.startTick, 2073);
  assert.equal(knife.weaponAction.endTick, 2137);
  assert.equal(knife.isShooting, false);
});

test('joining during inspection recovers the actual start and marks the return to idle only once', () => {
  const { equip, next } = fixture(343);
  equip('CKnife', 'knife', 515, 100);
  const inspecting = next(1000, 146).weaponAction;
  assert.equal(inspecting.kind, 'inspect');
  assert.equal(inspecting.startTick, 146);
  const returning = next(1001).weaponAction;
  assert.equal(returning.cancelTick, 344);
  assert.equal(returning.startTick, 146);
  assert.equal(next(1001).weaponAction.cancelTick, 344);
  assert.equal(next(50).weaponAction.cancelTick, 344);
  assert.equal(inspecting.cancelTick, undefined);
  const stab = next(503).weaponAction;
  assert.equal(stab.kind, 'fire');
  assert.equal(stab.variant, 503);
  assert.equal(stab.startTick, 347);
});

test('a long inspection can finish its authored take or be interrupted by a shot', () => {
  const { equip, next } = fixture(1);
  equip('CDEagle', 'deagle', 1, 101);
  const inspect = next(1000).weaponAction;
  for (let i = 0; i < 64 * 8.5; i++) assert.equal(next().weaponAction, inspect);
  assert.equal(next(100).weaponAction.kind, 'fire');
  next(1000);
  for (let i = 0; i < 64 * 10; i++) next();
  assert.equal(next().weaponAction, undefined);
});

test('holding a grenade does not count as firing, even across a long hold', () => {
  const { equip, next } = fixture(1);
  equip('CFlashbang', 'flashbang', 43, 100);
  assert.equal(next(200).isShooting, false);
  assert.equal(next(201).weaponAction.startTick, 1);
  assert.equal(next(201).weaponAction.startTick, 1);
  for (let i = 0; i < 360; i++) assert.equal(next().weaponAction.startTick, 1);
  const thrown = next(202);
  assert.equal(thrown.isShooting, true);
  assert.equal(thrown.weaponAction.startTick, 364);
  assert.equal(thrown.weaponAction.variant, 202);
});

test('same-packet switches and round resets cannot fire the wrong weapon', () => {
  const { equip, event, next } = fixture(9486);
  equip('CWeaponM4A1', 'm4a1_silencer', 60, 100);
  next(100, 9480);
  event('weapon_fire');
  equip('CKnife', 'knife', 515, 101);
  const drawn = next(11, 9487, 9551);
  assert.equal(drawn.weaponAction.kind, 'draw');
  assert.equal(drawn.isShooting, false);
  const slash = next(501);
  event('weapon_fire');
  event('round_start');
  assert.equal(next().weaponAction, undefined);
  assert.equal(slash.weaponAction.kind, 'fire');
});

test('missing state uses actual events and handles, never carries them across rounds, players or death', () => {
  const { player, equip, event, next } = fixture(1);
  equip('CAK47', 'ak47', 7, 123);
  assert.equal(next().weaponAction, undefined);
  event('inspect_weapon');
  assert.equal(next().weaponAction.kind, 'inspect');
  event('weapon_fire');
  assert.equal(next(50).weaponAction.kind, 'fire');
  equip('CAK47', 'ak47', 7, 999);
  assert.equal(next().weaponAction.kind, 'draw');
  event('weapon_reload');
  assert.equal(next().weaponAction.kind, 'reload');
  event('round_start');
  assert.equal(next().weaponAction, undefined);
  event('weapon_fire');
  assert.equal(next().isShooting, true);
  player.steamId = 'other';
  assert.equal(next().weaponAction, undefined);
  event('weapon_fire');
  assert.equal(next().isShooting, true);
  player.pawn.isAlive = false;
  assert.equal(next().weaponAction, undefined);
  player.pawn.isAlive = true;
  assert.equal(next().weaponAction, undefined);
});
