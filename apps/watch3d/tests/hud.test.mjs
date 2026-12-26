import assert from 'node:assert/strict';
import test from 'node:test';
import { HudLoadouts, originalOwner } from '../src/cstv/hud.ts';

test('observer inventory assigns slots by actual weapon and preserves stacks', () => {
  const cache = new HudLoadouts();
  const items = [
    { name: 'weapon_flashbang', defindex: 43, quantity: 2 },
    { name: 'weapon_knife', defindex: 515, quantity: 1 },
    { name: 'weapon_c4', defindex: 49, quantity: 1 },
    { name: 'weapon_ak47', defindex: 7, quantity: 1 },
    { name: 'weapon_taser', defindex: 31, quantity: 1 },
    { name: 'weapon_glock', defindex: 4, quantity: 1 },
    { name: 'weapon_smokegrenade', defindex: 45, quantity: 0 },
  ];
  const first = cache.read(1, items);
  assert.deepEqual(first, [
    { key: 'ak47', slot: 1, quantity: 1 },
    { key: 'glock', slot: 2, quantity: 1 },
    { key: 'knife_butterfly', slot: 3, quantity: 1 },
    { key: 'taser', slot: 3, quantity: 1 },
    { key: 'flashbang', slot: 4, quantity: 2 },
    { key: 'c4', slot: 5, quantity: 1 },
  ]);
  cache.read(2, []);
  assert.equal(cache.read(1, structuredClone(items)), first);
  items[0].quantity--;
  const next = cache.read(1, items);
  assert.notEqual(first, next);
  assert.equal(first[4].quantity, 2);
  assert.equal(next[4].quantity, 1);
  items[1].defindex = 507;
  assert.equal(cache.read(1, items)[2].key, 'knife_karambit');
  assert.deepEqual(cache.read(1, []), []);
});

test('original owner keeps all Steam ID bits and ignores absent owners', () => {
  assert.equal(originalOwner(17825793, 114497073), '76561198074762801');
  assert.equal(originalOwner(17825793, -1), originalOwner(17825793, 0xffffffff));
  assert.equal(originalOwner(17825793, 0), undefined);
  assert.equal(originalOwner(undefined, 114497073), undefined);
});
