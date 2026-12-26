import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';
import { parseCatalog, unpack } from '../src/renderer/viewmodel/equipment.ts';
import { worldAgentLook, worldWeaponLook } from '../src/renderer/viewmodel/lookKey.ts';

const raw = Buffer.from('watch3d-equipment-fixture');
const packed = Uint8Array.from(gzipSync(raw)).buffer;
const entry = { id: createHash('sha256').update(raw).digest('hex'), size: raw.length };

test('published rig and source indexes can reference only bounded content-addressed buffers', () => {
  assert.deepEqual(parseCatalog('rigs', { ak47: entry }).get('ak47'), entry);
  const sources = {
    'scripts/items/items_game.txt': entry,
    'watch3d/world_pose.json': entry,
  };
  const parsed = parseCatalog('sources', sources);
  assert.deepEqual(parsed.get('scripts/items/items_game.txt'), entry);
  assert.deepEqual(parsed.get('watch3d/world_pose.json'), entry);
  for (const index of [null, [], {}, { '../ak47': entry }, { ak47: { ...entry, size: 2 ** 30 } },
    { ak47: { ...entry, id: '../ak47.glb' } }, { ak47: { ...entry, id: [entry.id] } }]) {
    assert.throws(() => parseCatalog('rigs', index));
  }
  assert.throws(() => parseCatalog('sources', { 'weapons/models/ak47.vmdl_c': entry }));
});

test('gun switches cancel decompression and a stale or truncated payload cannot become an equipped model', async () => {
  const ctrl = new AbortController();
  assert.deepEqual(Buffer.from(await unpack(packed, entry, ctrl.signal)), raw);
  await assert.rejects(unpack(packed, { ...entry, size: 8 }, ctrl.signal), /Oversized/);
  await assert.rejects(unpack(packed, { ...entry, size: 96 }, ctrl.signal), /Damaged/);
  await assert.rejects(unpack(packed, { ...entry, id: '0'.repeat(64) }, ctrl.signal), /Damaged/);
  await assert.rejects(unpack(packed.slice(0, -3), entry, ctrl.signal));
  ctrl.abort();
  await assert.rejects(unpack(packed, entry, ctrl.signal), { name: 'AbortError' });
});

test('third-person look keys only trigger composition for custom agents, gloves, paints, or stickers', () => {
  const basePlayer = {
    id: 'p1', name: 'Player', team: 'T', alive: true, hp: 100, armor: 100, helmet: true,
    hasDefuser: false, hasBomb: false, money: 800, position: { x: 0, y: 0, z: 0 }, yaw: 0, pitch: 0,
    isCrouching: false, isScoped: false, weapon: 'AK-47', weaponDefIndex: 7,
  };
  assert.equal(worldAgentLook(basePlayer), undefined);
  assert.equal(worldAgentLook({ ...basePlayer, characterDefIndex: 5036 }), undefined);
  assert.deepEqual(JSON.parse(worldAgentLook({ ...basePlayer, characterDefIndex: 5500 })), {
    kind: 'worldagent', agent: 5500,
  });
  assert.deepEqual(
    JSON.parse(worldAgentLook({
      ...basePlayer,
      gloves: { defIndex: 5034, paintKit: 10063, seed: 587, wear: 0.14 },
    })),
    {
      kind: 'worldagent',
      agent: 5036,
      glove: { item: 5034, paint: { kit: 10063, seed: 587, wear: 0.14 } },
    },
  );
  assert.equal(worldWeaponLook(basePlayer), undefined);
  assert.equal(worldWeaponLook({ ...basePlayer, charm: { id: 37, seed: 0 } }), undefined);
  assert.deepEqual(
    JSON.parse(worldWeaponLook({
      ...basePlayer,
      paintKit: 282, paintSeed: 583, paintWear: 0.28,
      stickers: [{ id: 60, slot: 0, schemaSlot: 0, scale: 1, rotation: 0, wear: 0, offsetX: 0, offsetY: 0 }],
    })),
    {
      kind: 'worldweapon',
      item: 7,
      paint: { kit: 282, seed: 583, wear: 0.28 },
      stickers: [{ id: 60, slot: 0, schemaSlot: 0, scale: 1, rotation: 0, wear: 0, offsetX: 0, offsetY: 0 }],
    },
  );
});
