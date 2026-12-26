import assert from 'node:assert/strict';
import test from 'node:test';
import { Group, Vector3 } from 'three';
import { inspectRigClips, loadLocalRig, LocalRigError } from '../src/renderer/viewmodel/LocalRig.ts';
import { skinnedGlb as fixture } from './fixtures/skinnedGlb.mjs';

function x(rig, tick, weaponAction) {
  rig.pose({ tick: Math.floor(tick), tickRate: 64, matchTimeSec: tick / 64 }, { weaponAction });
  rig.model.updateMatrixWorld();
  const mesh = rig.model.getObjectByName('Sleeve');
  return mesh.applyBoneTransform(0, new Vector3(0, 0, -.4)).x;
}

const near = (actual, expected) => assert.ok(Math.abs(actual - expected) < 1e-6, actual + ' vs ' + expected);

test('a self-contained local GLB deforms real skin vertices on exact demo time', async () => {
  const rig = await loadLocalRig(fixture());
  assert.deepEqual(rig.clips, ['idle', 'fire', 'reload', 'draw', 'inspect']);
  near(x(rig, 96), .005);
  const shot = { kind: 'fire', startTick: 64 };
  near(x(rig, 96, shot), .01);
  near(x(rig, 96, { ...shot, startTick: 80 }), .005);
  near(x(rig, 128, shot), 0);
  near(x(rig, 96, { kind: 'draw', startTick: 64 }), .02);
  near(x(rig, 96, { kind: 'inspect', startTick: 64 }), .025);
  const reload = { kind: 'reload', startTick: 64, endTick: 192 };
  near(x(rig, 128, reload), .015);
  near(x(rig, 128, { ...reload, cancelTick: 96 }), 0);
  near(x(rig, 192, reload), 0);
  near(x(rig, 96.5, shot), .02 * 32.5 / 64);
  assert.equal(x(rig, 96, shot), x(rig, 96, shot));
  rig.dispose();
});

test('rig disposal detaches the model and releases skin palettes, meshes and materials exactly once', async () => {
  const rig = await loadLocalRig(fixture());
  const scene = new Group();
  scene.add(rig.model);
  const mesh = rig.model.getObjectByName('Sleeve');
  mesh.skeleton.computeBoneTexture();
  const resources = [mesh.geometry, mesh.material, mesh.skeleton.boneTexture];
  const released = resources.map(() => 0);
  resources.forEach((resource, index) => resource.addEventListener('dispose', () => { released[index]++; }));
  rig.dispose();
  rig.dispose();
  assert.equal(scene.children.length, 0);
  assert.equal(mesh.skeleton.boneTexture, null);
  assert.deepEqual(released, [1, 1, 1]);
});

test('custom take names map explicitly and a missing take falls back to idle', async () => {
  const rig = await loadLocalRig(fixture(['wait', 'reach']), { idle: 'wait', draw: 'reach' });
  assert.deepEqual(rig.clips, ['idle', 'draw']);
  near(x(rig, 96, { kind: 'draw', startTick: 64 }), .01);
  near(x(rig, 96, { kind: 'inspect', startTick: 64 }), .005);
  rig.dispose();
});

test('inspect reads only GLB metadata and recommends unique named clips without parsing a scene', async () => {
  const file = fixture(['Armature|Idle', 'Equip', 'idle', 'lookat03', 'FIRE', 'wait', '', undefined, ' ', 'FIRE'],
    doc => { delete doc.nodes; });
  const jsonLength = new DataView(await file.slice(0, 20).arrayBuffer()).getUint32(12, true);
  const reads = [];
  const metadata = await inspectRigClips({
    size: file.size,
    slice(start, end) {
      reads.push(end);
      return file.slice(start, end);
    },
    arrayBuffer() { assert.fail('inspecting names read the whole GLB'); },
  });
  assert.equal(Math.max(...reads), 28 + jsonLength);
  assert.ok(28 + jsonLength < file.size);
  assert.deepEqual(metadata, {
    clips: ['Armature|Idle', 'Equip', 'idle', 'lookat03', 'FIRE', 'wait'],
    names: { idle: 'idle', fire: 'FIRE', draw: 'Equip', inspect: 'lookat03' },
  });
});

test('arbitrary authored names can be assigned to all five actions and seek independently', async () => {
  const file = fixture(['检查|2', 'Weapon.036', '待机', 'A', 'B']);
  const { clips, names } = await inspectRigClips(file);
  assert.deepEqual(names, {});
  const [inspect, draw, idle, reload, fire] = clips;
  const rig = await loadLocalRig(file, { inspect, draw, idle, reload, fire });
  near(x(rig, 96), .015);
  near(x(rig, 96, { kind: 'fire', startTick: 64 }), .025);
  near(x(rig, 96, { kind: 'draw', startTick: 64 }), .01);
  near(x(rig, 80, { kind: 'inspect', startTick: 64 }), .0025);
  near(x(rig, 96, { kind: 'reload', startTick: 64 }), .02);
  near(x(rig, 96, { kind: 'fire', startTick: 64 }), .025);
  rig.dispose();
});

test('an unnamed take cannot shadow a later authored name assigned by the user', async () => {
  const file = fixture([undefined, 'animation_0']);
  const { clips } = await inspectRigClips(file);
  assert.deepEqual(clips, ['animation_0']);
  const rig = await loadLocalRig(file, { idle: clips[0] });
  near(x(rig, 96), .01);
  rig.dispose();
});

test('empty overrides disable recommended clips while omitted actions keep automatic matching', async () => {
  const file = fixture();
  const { names } = await inspectRigClips(file);
  assert.deepEqual(names, {
    idle: 'Armature|idle', fire: 'custom_shoot01', reload: 'reload', draw: 'Draw', inspect: 'lookat02',
  });
  const rig = await loadLocalRig(file, { fire: '', draw: '', inspect: '' });
  assert.deepEqual(rig.clips, ['idle', 'reload']);
  near(x(rig, 96, { kind: 'fire', startTick: 64 }), .005);
  near(x(rig, 96, { kind: 'reload', startTick: 64 }), .015);
  rig.dispose();
});

test('one track cannot drive two mixer actions and explicit choices take precedence', async () => {
  const file = fixture(['idle_fire', 'reload_draw', 'other']);
  const { names } = await inspectRigClips(file);
  assert.deepEqual(names, { idle: 'idle_fire', reload: 'reload_draw' });
  const automatic = await loadLocalRig(file);
  assert.deepEqual(automatic.clips, ['idle', 'reload']);
  near(x(automatic, 96, { kind: 'fire', startTick: 80 }), .005);
  automatic.dispose();
  const rig = await loadLocalRig(file, { draw: 'reload_draw' });
  assert.deepEqual(rig.clips, ['idle', 'draw']);
  near(x(rig, 96, { kind: 'draw', startTick: 64 }), .01);
  rig.dispose();
  for (const overrides of [{ idle: '' }, { fire: 'absent' }, { idle: 'other', inspect: 'other' }]) {
    await assert.rejects(loadLocalRig(file, overrides), isError('clips'));
  }
});

function isError(code) {
  return error => error instanceof LocalRigError && error.code === code;
}

async function fails(file, code) {
  for (const read of [inspectRigClips, loadLocalRig]) await assert.rejects(read(file), isError(code));
}

test('refuse external resources before parsing the scene, including unused image URLs', async () => {
  for (const uri of ['https://example.invalid/texture', 'texture.png', 'blob:somewhere']) {
    await fails(fixture(['idle'], d => { d.images = [{ uri }]; }), 'external');
  }
  await fails(fixture(['idle'], d => { d.buffers[0].uri = 'data.bin'; }), 'external');
});

test('reject an oversized, malformed, animation-free or unskinned file with a specific reason', async () => {
  await fails({ size: 129 * 1024 * 1024 }, 'size');
  await fails(new File(['not GLB'], 'bad.glb'), 'format');
  const broken = await fixture().arrayBuffer();
  new DataView(broken).setUint32(12, broken.byteLength, true);
  await fails(new File([broken], 'truncated.glb'), 'format');
  await fails(fixture([123]), 'format');
  await fails(fixture(['', ' ', undefined]), 'clips');
  await fails(fixture([]), 'clips');
  await assert.rejects(loadLocalRig(fixture(['fire'])), isError('clips'));
  await assert.rejects(loadLocalRig(fixture(['idle'], d => { delete d.nodes[1].skin; })), isError('skin'));
});
