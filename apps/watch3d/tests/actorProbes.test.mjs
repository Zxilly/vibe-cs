import test from 'node:test';
import assert from 'node:assert/strict';
import { gzipSync } from 'node:zlib';
import { decodeProbes, loadProbes, sampleWeaponProbe } from '../src/renderer/actorProbes.ts';

test('a weapon samples incident light in front of the actual eye, including when crouched', () => {
  const player = { position: { x: 110, y: 20, z: -72 }, eyeHeight: 46, yaw: 90, pitch: 0 };
  const probes = { sample: p => p };
  assert.deepEqual(sampleWeaponProbe(probes, player), { x: 110, y: 36, z: -26 });
  assert.deepEqual(sampleWeaponProbe(probes, { ...player, pitch: 90 }), { x: 110, y: 20, z: -42 });
  assert.equal(sampleWeaponProbe(undefined, player), undefined);
});

const header = { origin: [-100, 80, 200], step: 96, dimensions: [2, 2, 2], revision: 'map1' };
function packed(fields = {}, size = 8) {
  const cells = Buffer.alloc(4 * size);
  for (let i = 0; i < size; i++) {
    cells.set([i & 1 ? 255 : 0, i & 2 ? 255 : 0, i & 4 ? 255 : 0, i & 1 ? 255 : 0], i * 4);
  }
  return gzipSync(Buffer.concat([Buffer.from(JSON.stringify({ ...header, ...fields }) + '\n'), cells]));
}

test('light probes filter six-face averages in encoded space and sun visibility linearly', async () => {
  const probes = await decodeProbes(packed(), 'map1');
  assert.deepEqual(probes.sample({ x: -100, y: 80, z: 200 }), { rgb: [0, 0, 0], sun: 0 });
  assert.deepEqual(probes.sample({ x: -4, y: 176, z: 296 }), { rgb: [4, 4, 4], sun: 1 });
  assert.deepEqual(probes.sample({ x: -76, y: 128, z: 272 }), { rgb: [.25, 1, 2.25], sun: .25 });
  assert.equal(probes.sample({ x: -100, y: 80, z: 199 }), undefined);
  assert.equal(probes.sample({ x: -100, y: NaN, z: 200 }), undefined);
});

test('partial grids and incorrect map revisions never supply lighting', async () => {
  for (const data of [packed({}, 7), packed({ dimensions: [0, 2, 2] }), packed({ step: 0 }),
    packed({ revision: 'map2' }), packed({ origin: [0, 1, null] }), gzipSync('no-header')]) {
    await assert.rejects(decodeProbes(data, 'map1'), /Invalid/);
  }
});

test('map switches cancel optional probe loading before it can affect the next POV', async () => {
  const signal = AbortSignal.abort();
  assert.equal(await loadProbes('https://example.test/maps/de_test/scene.gltf', 'map1', signal), undefined);
});
