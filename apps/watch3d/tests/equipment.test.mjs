import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';
import { parseCatalog, unpack } from '../src/renderer/viewmodel/equipment.ts';

const raw = Buffer.from('watch3d-equipment-fixture');
const packed = Uint8Array.from(gzipSync(raw)).buffer;
const entry = { id: createHash('sha256').update(raw).digest('hex'), size: raw.length };

test('published rig and source indexes can reference only bounded content-addressed buffers', () => {
  assert.deepEqual(parseCatalog('rigs', { ak47: entry }).get('ak47'), entry);
  const sources = { 'scripts/items/items_game.txt': entry };
  assert.deepEqual(parseCatalog('sources', sources).get('scripts/items/items_game.txt'), entry);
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
