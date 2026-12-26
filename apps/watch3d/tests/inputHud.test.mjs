import assert from 'node:assert/strict';
import test from 'node:test';
import { TeamNumber } from 'cs2parser/browser';
import { createFrameReader } from '../src/cstv/decodeFrames.ts';

function fixture() {
  let sample;
  const reader = createFrameReader(frame => { sample = frame.players[0]; });
  const pawn = { isAlive: true, entity: { properties: {} } };
  const player = { userSlot: 4, teamNumber: TeamNumber.Terrorists, pawn };
  Object.defineProperty(reader, 'playerControllers', { value: [player] });
  return {
    reader, player,
    tick(tick) {
      reader.emit('tickend', tick);
      return sample;
    },
    command(slot, bits) {
      const cmd = bits == null ? null : { base: { buttons_pb: { buttonstate1: String(bits) } } };
      reader.emit('usercommand', { playerSlot: slot, cmd });
    },
  };
}

test('input is per tick and slot, keeps inspect and distinguishes idle from unknown', () => {
  const { command, tick } = fixture();
  command(4, 1);
  tick(-1);
  assert.equal(tick(0).buttons, undefined);
  command(4, 2 ** 35 + 8);
  command(3, 0);
  assert.equal(tick(1).buttons, 2 ** 35 + 8);
  assert.equal(tick(2).buttons, undefined);
  command(4, 0);
  assert.equal(tick(3).buttons, 0);
  command(4, 8);
  command(4, null);
  assert.equal(tick(4).buttons, undefined);
  command(4, (1n << 63n) + 1n);
  assert.equal(tick(5).buttons, 1);
});

test('POV reads camera and active weapon data, including an empty clip', () => {
  const { reader, player, tick } = fixture();
  const camera = player.pawn.entity.properties;
  camera['CCSPlayerPawn.m_vecViewOffset.m_vecZ'] = 46.5;
  camera['CCSPlayerPawn.CCSPlayer_CameraServices.m_iFOV'] = 40;
  player.inventory = { items: [], activeItem: { className: 'CWeaponAWP', entityId: 4, name: 'awp' } };
  reader.entities[4] = { properties: {
    'CWeaponAWP.m_iClip1': 0, 'CWeaponAWP.m_pReserveAmmo': new Int32Array([2, 0]),
  } };
  const scoped = tick(1);
  assert.equal(scoped.eyeHeight, 46.5);
  assert.equal(scoped.fov, 40);
  assert.equal(scoped.ammo, 0);
  assert.equal(scoped.reserveAmmo, 2);
  camera['CCSPlayerPawn.CCSPlayer_CameraServices.m_iFOV'] = 0;
  player.inventory.activeItem = { className: 'CKnife', entityId: 5, name: 'knife' };
  reader.entities[5] = { properties: {
    'CKnife.m_iClip1': 0, 'CKnife.m_pReserveAmmo': new Int32Array([1, 1]),
  } };
  const knife = tick(2);
  assert.equal(knife.fov, undefined);
  assert.equal(knife.ammo, undefined);
  assert.equal(knife.reserveAmmo, undefined);
});

test('network flash reports decay between updates without re-triggering the onset', () => {
  const { player, tick } = fixture();
  const pawn = player.pawn.entity.properties;
  const field = 'CCSPlayerPawn.m_flFlashDuration';
  pawn[field] = 4;
  assert.equal(tick(64).flashDuration, 4);
  assert.equal(tick(128).flashDuration, 3);
  pawn[field] = 2;
  assert.equal(tick(192).flashOnsetTick, 64);
  assert.equal(tick(320).flashDuration, 0);
  pawn[field] = 3;
  assert.equal(tick(321).flashOnsetTick, 321);
  pawn[field] = 0;
  assert.equal(tick(322).flashDuration, 0);
});
