import assert from 'node:assert/strict';
import test from 'node:test';
import { createFrameReader } from '../src/cstv/decodeFrames.ts';

test('grenade removal before the detonation preserves exactly one landing and the original trajectory', () => {
  const frames = [];
  const parser = createFrameReader(frame => frames.push(frame));
  function projectile(id, className, thrower) {
    parser.emit('entitycreated', [id, 0, 0, className, 3]);
    parser.entities[id] = { className, properties: { [className + '.m_hThrower']: thrower } };
  }
  projectile(7, 'CFlashbangProjectile', 33);
  projectile(8, 'CMolotovProjectile', 42);
  projectile(9, 'CMolotovProjectile', 42 + 16384); // Same pawn index, different spawn.
  projectile(10, 'CFlashbangProjectile', 55);
  parser.emit('tickend', 1);
  for (const id of [7, 8, 9, 10]) parser.emit('entitydeleted', id);
  parser.entities[11] = { className: 'CInferno', properties: { 'CInferno.m_hOwnerEntity': 42 } };
  const flash = { x: 3, y: 2, z: 1 };
  const fire = { x: 5, y: 7, z: 9 };
  parser.gameEvents.emit('flashbang_detonate', { entityid: 7, ...flash });
  parser.gameEvents.emit('inferno_startburn', { entityid: 11, ...fire });
  parser.emit('tickend', 2);
  parser.emit('tickend', 3);
  assert.deepEqual(frames[1].grenades.map(g => [g.id, g.detonated, g.position]), [
    ['7:3', true, flash], ['8:3', true, fire],
  ]);
  assert.equal(frames[1].grenades[0].trail.length, 2);
  assert.equal(frames[0].grenades[0].trail.length, 1);
  assert.equal(frames[0].grenades[0].detonated, false);
  assert.equal(frames[2].grenades.length, 0);
});
