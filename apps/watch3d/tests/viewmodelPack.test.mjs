import assert from 'node:assert/strict';
import test from 'node:test';
import { Group, Vector3 } from 'three';
import { loadLocalRig } from '../src/renderer/viewmodel/LocalRig.ts';
import { sampleEffects } from '../src/renderer/viewmodel/rigEffects.ts';
import { RigSelection } from '../src/renderer/viewmodel/RigSelection.ts';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { RigAttachments } from '../src/renderer/viewmodel/rigAttachments.ts';
import { skinnedGlb } from './fixtures/skinnedGlb.mjs';

function pending() {
  const requests = [];
  const selection = new RigSelection((key, signal) => {
    const { promise, resolve } = Promise.withResolvers();
    requests.push({ key, signal, resolve });
    return promise;
  });
  return { selection, requests };
}

const rig = () => ({ disposed: 0, dispose() { this.disposed++; } });

test('preparing the next recorded switch keeps the selected GLB alive and skips other players', async () => {
  const { selection, requests } = pending();
  const timeline = new FrameTimeline();
  const player = { id: 'p', activeWeapon: 'ak47', alive: true };
  for (const [tick, name] of ['ak47', 'knife', 'awp'].entries()) {
    timeline.push({ tick, tickRate: 1, matchTimeSec: tick,
      players: [{ ...player, id: 'other', activeWeapon: 'elite' }, { ...player, activeWeapon: name }] });
  }
  const ak = rig(), knife = rig();
  selection.select('ak47');
  requests[0].resolve(ak);
  await Promise.resolve();
  selection.prepareNext(player, 0, timeline);
  assert.equal(selection.select('ak47'), ak);
  assert.equal(selection.select('knife'), undefined);
  assert.deepEqual(requests.map(r => r.key), ['ak47', 'knife']);
  requests[1].resolve(knife);
  await Promise.resolve();
  assert.equal(selection.select('knife'), knife);
  selection.prepareNext({ ...player, activeWeapon: 'knife' }, 1, timeline);
  assert.equal(requests[2].key, 'awp');
  selection.clear();
  assert.ok(requests[2].signal.aborted);
});

test('a paused POV requests once, discards stale decodes and lets a manual import win', async () => {
  const { selection, requests } = pending();
  const stale = rig(), superseded = rig(), manual = rig(), late = rig();
  assert.equal(selection.select('ak47'), undefined);
  assert.equal(selection.select('ak47'), undefined);
  assert.equal(requests.length, 1);
  selection.select('awp');
  assert.ok(requests[0].signal.aborted);
  selection.set('awp', manual);
  assert.ok(requests[1].signal.aborted);
  requests[0].resolve(stale);
  requests[1].resolve(superseded);
  await Promise.resolve();
  assert.equal(stale.disposed, 1);
  assert.equal(superseded.disposed, 1);
  assert.equal(selection.select('awp'), manual);
  selection.set('awp', null);
  assert.equal(manual.disposed, 1);
  selection.select('awp');
  selection.clear();
  assert.ok(requests[2].signal.aborted);
  requests[2].resolve(late);
  await Promise.resolve();
  assert.equal(late.disposed, 1);
});

test('changing the folder invalidates outstanding loads and preserves manual bindings', async () => {
  const { selection, requests } = pending();
  const old = rig(), chosen = rig(), manual = rig();
  selection.set('glock', manual);
  assert.equal(selection.select('ak47'), undefined);
  selection.setFolder(key => key === 'ak47' ? Promise.resolve(chosen) : undefined);
  assert.ok(requests[0].signal.aborted);
  requests[0].resolve(old);
  selection.select('ak47');
  await Promise.resolve();
  assert.equal(old.disposed, 1);
  assert.equal(requests.length, 1);
  assert.equal(selection.select('ak47'), chosen);
  selection.select('awp');
  assert.equal(requests[1].key, 'awp');
  selection.setFolder();
  assert.equal(chosen.disposed, 1);
  assert.equal(selection.select('glock'), manual);
  selection.select('ak47');
  assert.equal(requests[2].key, 'ak47');
  selection.clear();
});

test('only two recent pack weapons stay resident and a missing key does not evict them', async () => {
  const { selection, requests } = pending();
  const a = rig(), b = rig(), c = rig(), manual = rig();
  const load = async (key, value) => {
    selection.select(key);
    requests.at(-1).resolve(value);
    await Promise.resolve();
    assert.equal(selection.select(key), value);
  };
  await load('ak47', a);
  await load('glock', b);
  await load('unknown', undefined);
  assert.equal(selection.select('ak47'), a);
  assert.equal(requests.length, 3);
  await load('knife', c);
  assert.equal(b.disposed, 1);
  assert.equal(a.disposed, 0);
  selection.set('ak47', manual);
  assert.equal(a.disposed, 1);
  assert.equal(selection.select('ak47'), manual);
  selection.clear();
  assert.equal(c.disposed, 1);
  assert.equal(manual.disposed, 1);
});

const frame = { tick: 65, tickRate: 64, matchTimeSec: 65 / 64 };
const player = { alive: true, activeWeapon: 'ak47', weaponAction: { kind: 'fire', startTick: 64 } };

test('the muzzle follows its animated bone once under a mirrored camera and leaves spent cases behind', async () => {
  const model = await loadLocalRig(skinnedGlb(undefined, doc => {
    doc.nodes[0].name = 'wpn_weapon_offset';
    doc.nodes[1].name = 'Weapon';
    doc.nodes.push({ name: 'ViewmodelRoot', children: [0], scale: [.0254, .0254, .0254] });
    doc.scenes[0].nodes = [1, 2];
  }));
  const scene = new Group();
  scene.scale.x = -1;
  scene.add(model.model);
  const sockets = new RigAttachments('ak47', model);
  const port = sockets.port(false).clone();
  const point = new Vector3();
  const fx = sampleEffects(frame, player);
  model.pose(frame, player);
  assert.ok(sockets.update(fx, false, point));
  const x = point.x;
  assert.ok(x > 0);
  model.pose({ ...frame, tick: 66, matchTimeSec: 66 / 64 }, player);
  sockets.update(fx, false, point);
  assert.ok(point.x > x);
  assert.deepEqual(sockets.port(false), port);
  model.dispose();
});
