import assert from 'node:assert/strict';
import test from 'node:test';
import { Bone, Group, Matrix4, Quaternion, Skeleton, Vector3 } from 'three';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { CharmSwing } from '../src/renderer/viewmodel/charmSwing.ts';

const mount = { index: 1, parent: 0, bind: { translation: [3, 1, -2], rotation: [0, 0, 0, 1], scale: 1 } };
const identity = new Quaternion();
const down = new Vector3(0, 0, -1);

function fixture() {
  const root = new Group(), parent = new Bone();
  root.rotation.x = -Math.PI / 2; // Source Z-up to the renderer's Y-up.
  root.add(parent);
  parent.position.set(1, 2, 3);
  const inverse = new Matrix4().makeTranslation(-1, -2, -3);
  const skin = new Skeleton([parent, parent], [inverse, inverse]);
  const charm = new CharmSwing(skin, mount);
  function pose(f, timeline) {
    charm.pose(f, f.players[0], identity, timeline);
    root.updateMatrixWorld();
    return down.clone().applyQuaternion(charm.bone.quaternion);
  }
  return { root, parent, skin, charm, pose };
}

function frame(tick, props = {}, roundNumber = 1) {
  const p = { id: '1', activeWeapon: 'ak47', weaponDefIndex: 7, alive: true, yaw: 0, pitch: 0,
    position: { x: 0, y: 0, z: 0 }, charm: { id: 37, seed: 1 }, ...props };
  return { tick, tickRate: 64, matchTimeSec: tick / 64, score: { roundNumber }, players: [p] };
}

const shot = { weaponAction: { kind: 'fire', startTick: 64 } };

test('the VPK ring remains fixed on an animated offset receiver while the pendant swings', () => {
  const { root, parent, skin, charm, pose } = fixture();
  assert.equal(skin.bones[1], charm.bone);
  assert.equal(charm.bone.parent, parent);
  const ring = new Vector3(4, 3, 1), tip = ring.clone().add(down);
  const skinPoint = (joint, p) => p.clone().applyMatrix4(skin.boneInverses[joint]).applyMatrix4(skin.bones[joint].matrixWorld);
  pose(frame(64));
  assert.ok(skinPoint(1, tip).distanceTo(skinPoint(0, tip)) < 1e-7);
  for (const mirror of [1, -1]) {
    root.scale.x = mirror;
    parent.rotation.y = .9;
    const dir = pose(frame(70, shot));
    assert.ok(Math.abs(dir.angleTo(down) - 28 * Math.PI / 180) < 1e-7);
    assert.ok(skinPoint(1, ring).distanceTo(skinPoint(0, ring)) < 1e-7);
    assert.ok(skinPoint(1, tip).distanceTo(skinPoint(0, tip)) > .3);
  }
});

test('recoil is sampled once at fire time, damps and is reproducible after pause and seek', () => {
  const { pose } = fixture();
  const history = new FrameTimeline();
  for (let tick = 64; tick <= 160; tick++) history.push(frame(tick, shot));
  const peak = pose(frame(69, shot), history);
  assert.ok(peak.x > .2);
  assert.deepEqual(pose(frame(69, shot)), peak);
  assert.ok(pose(frame(79, shot), history).x < 0);
  assert.ok(pose(frame(160, shot), history).distanceTo(down) < 1e-7);
  assert.deepEqual(pose(frame(69, shot), history), peak);
});

test('inspection can lift the charm away from the receiver but cannot rotate it into the receiver', () => {
  const { parent, pose } = fixture();
  parent.rotation.x = .35;
  assert.ok(pose(frame(1)).distanceTo(down) < 1e-7);
  parent.rotation.x = -.35;
  assert.ok(pose(frame(1)).y > .3);
});

test('picking up the same charm with another anchor or drawing it again clears previous recoil', () => {
  const { pose } = fixture();
  const pickup = { charm: { id: 37, seed: 1, anchor: [4, 1, -1] } };
  for (const change of [pickup, { weaponOwner: 'another' }, { weaponAction: { kind: 'draw', startTick: 68 } }]) {
    const history = new FrameTimeline();
    history.push(frame(64, shot));
    history.push(frame(67, shot));
    history.push(frame(68, change));
    assert.ok(pose(frame(68, change), history).distanceTo(down) < 1e-7);
  }
  const next = frame(70, { ...pickup, weaponAction: { kind: 'fire', startTick: 68 } });
  const history = new FrameTimeline();
  history.push(frame(64, shot));
  history.push(frame(67, shot));
  history.push(next);
  assert.deepEqual(pose(next, history), pose(next));
  assert.ok(pose(next).x > .1);
});

test('acceleration moves the charm, with no impulse from a teleport, past pickup or different round', () => {
  const { pose } = fixture();
  function sample(x, override, round = 1) {
    const history = new FrameTimeline();
    history.push(frame(62));
    history.push(frame(63, override, round));
    history.push(frame(64, { position: { x, y: 0, z: 0 } }));
    return pose(frame(69), history);
  }
  assert.ok(sample(2).x < -.2);
  assert.ok(sample(64).distanceTo(down) < 1e-7);
  assert.ok(sample(2, { charm: { id: 12 } }).distanceTo(down) < 1e-7);
  assert.ok(sample(2, { activeWeapon: 'knife' }).distanceTo(down) < 1e-7);
  assert.ok(sample(2, {}, 2).distanceTo(down) < 1e-7);
});
