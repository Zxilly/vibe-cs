import assert from 'node:assert/strict';
import test from 'node:test';
import { Group, Vector3 } from 'three';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { inspectRigClips, loadLocalRig, LocalRigError } from '../src/renderer/viewmodel/LocalRig.ts';
import { skinnedGlb as fixture } from './fixtures/skinnedGlb.mjs';

function frame(tick, player, roundNumber = 1) {
  return { tick: Math.floor(tick), tickRate: 64, matchTimeSec: tick / 64, score: { roundNumber },
    players: [{ id: 'p', alive: true, activeWeapon: 'test', ...player }] };
}

function x(rig, tick, weaponAction, player, timeline) {
  const f = frame(tick, { ...player, weaponAction });
  rig.pose(f, f.players[0], timeline);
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

test('automatic matching selects the main take before modifiers and keeps an empty reload through insertion', async () => {
  const file = fixture(['idle_slide_back', 'shoot_empty', 'shoot', 'reload_empty', 'reload', 'idle',
    'draw_silenced', 'draw', 'lookat01_draw', 'lookat01']);
  assert.deepEqual((await inspectRigClips(file)).names,
    { idle: 'idle', fire: 'shoot', reload: 'reload', draw: 'draw', inspect: 'lookat01' });
  const rig = await loadLocalRig(file);
  const shot = { kind: 'fire', startTick: 64 };
  near(x(rig, 96, shot, { ammo: 1 }), .015);
  near(x(rig, 96, shot, { ammo: 0 }), .01);
  near(x(rig, 96, undefined, { ammo: 0 }), .005);
  near(x(rig, 96, { kind: 'draw', startTick: 64 }, { silenced: true }), .035);
  const timeline = new FrameTimeline();
  timeline.push(frame(63, { ammo: 0 }));
  const reload = { kind: 'reload', startTick: 64, insertTick: 94 };
  near(x(rig, 96, reload, { ammo: 12 }, timeline), .02);
  near(x(rig, 96, reload, { ammo: 12 }), .025);
  rig.dispose();

  const custom = await loadLocalRig(file, { idle: 'idle', fire: 'shoot', draw: 'shoot_empty' });
  near(x(custom, 96, shot, { ammo: 0 }), .015);
  near(x(custom, 96, undefined, { ammo: 0 }), .03);
  near(x(custom, 96, { kind: 'draw', startTick: 64 }, { silenced: true }), .01);
  custom.dispose();
});

test('alternating pistols, last shots and empty chambers use the matching hand', async () => {
  const rig = await loadLocalRig(fixture(['idle', 'shoot_right', 'shoot_left', 'shoot_leftlast',
    'shoot_rightlast', 'idle_leftempty', 'idle_leftrightempty']));
  const right = { kind: 'fire', startTick: 64, variant: 101 };
  const left = { ...right, variant: 100 };
  near(x(rig, 96, right, { ammo: 8 }), .01);
  near(x(rig, 96, left, { ammo: 7 }), .015);
  near(x(rig, 96, left, { ammo: 1 }), .02);
  near(x(rig, 96, { kind: 'fire', startTick: 64 }, { ammo: 1 }), .02);
  near(x(rig, 96, right, { ammo: 0 }), .025);
  near(x(rig, 160, left, { ammo: 1 }), .03);
  near(x(rig, 160, right, { ammo: 0 }), .035);
  rig.dispose();
});

test('knife swings and grenade pin, hold and throw are separate authored takes', async () => {
  const knife = await loadLocalRig(fixture(['idle', 'fire_light_hit', 'light_miss', 'heavy_hit', 'heavy_miss']));
  const fire = variant => ({ kind: 'fire', startTick: 64, variant });
  for (let i = 0; i < 4; i++) near(x(knife, 96, fire(500 + i)), (i + 2) * .005);
  knife.dispose();
  const grenade = await loadLocalRig(fixture(['idle', 'fire_throw_overhand', 'pullpin', 'throwcharge_high',
    'throwcharge_mid', 'throwcharge_low', 'throw_underhand']));
  near(x(grenade, 96, fire(200)), .015);
  near(x(grenade, 160, fire(200)), .03);
  near(x(grenade, 160, fire(201), { buttons: 1 }), .02);
  near(x(grenade, 160, fire(201), { buttons: 2049 }), .025);
  near(x(grenade, 160, fire(201), { buttons: 2048 }), .03);
  const timeline = new FrameTimeline();
  timeline.push(frame(63, { buttons: 2048 }));
  near(x(grenade, 96, fire(202), { buttons: 0 }, timeline), .035);
  near(x(grenade, 96, fire(202), { buttons: 1 }), .01);
  grenade.dispose();
});

test('a burst blends two cursors on the same take deterministically across seeks', async () => {
  const rig = await loadLocalRig(fixture());
  const first = { kind: 'fire', startTick: 64 };
  const next = { kind: 'fire', startTick: 96 };
  const timeline = new FrameTimeline();
  timeline.push(frame(95, { weaponAction: first }));
  near(x(rig, 96, next, {}, timeline), .01);
  const transition = x(rig, 97, next, {}, timeline);
  assert.ok(transition > .004 && transition < .006);
  near(x(rig, 99, next, {}, timeline), .02 * 3 / 64);
  near(x(rig, 97, next, {}, timeline), transition);
  for (const [player, round] of [[{ id: 'other' }], [{ activeWeapon: 'new' }], [{ alive: false }], [{}, 2]]) {
    timeline.push(frame(95, { ...player, weaponAction: first }, round));
    near(x(rig, 96, next, {}, timeline), 0);
  }
  rig.dispose();
});

test('inspect during a draw selects the transition take and blends out on cancellation', async () => {
  const rig = await loadLocalRig(fixture(['idle', 'draw', 'lookat01', 'lookat01_draw']));
  const timeline = new FrameTimeline();
  timeline.push(frame(63, { weaponAction: { kind: 'draw', startTick: 32, endTick: 96 } }));
  const inspect = { kind: 'inspect', startTick: 64 };
  near(x(rig, 64, inspect, {}, timeline), .01);
  near(x(rig, 96, inspect, {}, timeline), .02);
  const stop = { ...inspect, cancelTick: 96 };
  const transition = x(rig, 100, stop, {}, timeline);
  assert.ok(transition > .01 && transition < .02);
  near(x(rig, 100, { ...stop, variant: 1001 }, {}, timeline), .04 * 36 / 64);
  near(x(rig, 104, stop, {}, timeline), .01 * 40 / 64);
  near(x(rig, 96, inspect, {}, timeline), .02);
  near(x(rig, 96, inspect), .015);
  // Equipping another copy of the same weapon starts a fresh draw.
  near(x(rig, 64, { kind: 'draw', startTick: 64 }, {}, timeline), 0);
  rig.dispose();
});

test('a new plant after a cancelled attempt uses only the current arming interval', async () => {
  const rig = await loadLocalRig(fixture(['idle', 'fire_plant']));
  const timeline = new FrameTimeline();
  const plant = { activeWeapon: 'c4', isPlanting: true };
  timeline.push(frame(32, plant));
  timeline.push(frame(63, { ...plant, isPlanting: false }));
  timeline.push(frame(64, plant));
  near(x(rig, 96, undefined, plant, timeline), .01);
  near(x(rig, 48, undefined, plant, timeline), .005);
  near(x(rig, 96, undefined, plant, timeline), .01);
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
