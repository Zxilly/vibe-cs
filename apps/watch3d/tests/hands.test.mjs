import assert from 'node:assert/strict';
import test from 'node:test';
import { Group, Vector3 } from 'three';
import { disposeTree } from '../src/renderer/resources.ts';
import { ViewHands } from '../src/renderer/viewmodel/hands.ts';

const rifle = { team: 'CT', kind: 'rifle', support: new Vector3(0, .066, -.29) };

function rig() {
  const hands = new ViewHands(), grip = new Group();
  grip.position.set(.17, -.12, -.34);
  grip.rotation.set(.18, .57, -.39);
  const right = hands.group.getObjectByName('right-hand');
  const left = hands.group.getObjectByName('left-hand');
  return { hands, grip, right, left };
}

test('support, magazine and bolt grips follow a tilted weapon in local metres', () => {
  const { hands, grip, right, left } = rig();
  const boltTarget = new Vector3(.065, .076, -.064);
  const magazine = new Vector3(-.04, -.18, -.12);
  for (const [support, gripMix, rightBolt] of [[rifle.support, 0, 0], [magazine, 1, 0], [rifle.support, 0, 1]]) {
    hands.pose(grip, { ...rifle, support, gripMix, rightBolt, boltTarget });
    assert.ok(left.position.distanceTo(grip.localToWorld(support.clone())) < 1e-8);
    assert.ok(right.position.distanceTo(grip.localToWorld(boltTarget.clone().multiplyScalar(rightBolt))) < 1e-8);
    if (gripMix) {
      assert.ok(left.quaternion.angleTo(grip.quaternion) < 1e-7);
      assert.equal(left.morphTargetInfluences[2], 0);
    } else {
      assert.ok(left.morphTargetInfluences[2] > 0 && left.morphTargetInfluences[2] < 1);
    }
    if (rightBolt) assert.deepEqual(right.morphTargetInfluences, [0, 0, 0]);
    hands.group.updateMatrixWorld(true);
    for (const mesh of hands.group.children) assert.ok(mesh.matrixWorld.elements.every(Number.isFinite));
    for (const [name, hand] of [['right', right], ['left', left]]) {
      const forearm = hands.group.getObjectByName(name + '-forearm');
      const wrist = hand.localToWorld(new Vector3(.018, -.018, .046));
      assert.ok(forearm.position.distanceTo(wrist) < 1e-8);
    }
  }
});

test('dual triggers, throwing and knife guard leave no pose state on a backwards seek', () => {
  const { hands, grip, right, left } = rig();
  const leftGrip = new Group();
  leftGrip.position.set(-.16, -.16, -.37);
  const snapshot = () => hands.group.children.map(mesh => {
    mesh.updateMatrix();
    return [...mesh.matrix.elements, ...(mesh.morphTargetInfluences || [])];
  });
  hands.pose(grip, rifle);
  const start = snapshot();
  for (const leftFire of [true, false]) {
    hands.pose(grip, { ...rifle, kind: 'pistol', leftGrip, trigger: .6, leftFire });
    assert.deepEqual(left.position, leftGrip.position);
    assert.deepEqual((leftFire ? left : right).morphTargetInfluences, [.4, .6, 0]);
    assert.deepEqual((leftFire ? right : left).morphTargetInfluences, [1, 0, 0]);
  }
  hands.pose(grip, { ...rifle, kind: 'grenade', rightRelease: 1 });
  assert.deepEqual(right.morphTargetInfluences, [0, 0, 1]);
  hands.pose(grip, { ...rifle, kind: 'knife', team: 'T' });
  assert.deepEqual(left.morphTargetInfluences, [0, 0, 1]);
  assert.ok(left.position.x < 0 && right.position.x > 0);
  hands.pose(grip, rifle);
  assert.deepEqual(snapshot(), start);
});

test('both gloves share geometry with complete, finite finger morphs and independent weights', () => {
  const { right, left } = rig();
  assert.equal(right.geometry, left.geometry);
  assert.notEqual(right.morphTargetInfluences, left.morphTargetInfluences);
  for (const name of ['position', 'normal']) {
    const geometry = right.geometry;
    for (const target of geometry.morphAttributes[name]) {
      assert.equal(target.count, geometry.attributes[name].count);
      assert.ok(target.array.every(Number.isFinite));
    }
  }
});

test('the supporting elbow bends underneath a shouldered rifle and returns there after releasing it', () => {
  const { hands, grip } = rig();
  grip.position.set(.182, -.203, -.314);
  grip.rotation.set(.018, -.022, -.025);
  const forearm = hands.group.getObjectByName('left-forearm');
  const elbowAt = release => {
    hands.pose(grip, { ...rifle, support: new Vector3(0, .071, -.277), release });
    return forearm.localToWorld(new Vector3(0, 0, .30));
  };
  const braced = elbowAt(0);
  assert.ok(braced.y < forearm.position.y - .15);
  assert.ok(Math.abs(braced.x - forearm.position.x) < .13);
  assert.ok(Math.abs(braced.distanceTo(forearm.position) - .30) < 1e-6);
  assert.ok(elbowAt(1).distanceTo(braced) > .04);
  assert.deepEqual(elbowAt(0), braced);
});

test('leather and cloth use separate surface detail and release each shared texture once', t => {
  // Browser disposal also handles ImageBitmaps. Node only has our raw pixel arrays.
  if (!('ImageBitmap' in globalThis)) {
    globalThis.ImageBitmap = class {};
    t.after(() => { delete globalThis.ImageBitmap; });
  }
  const { hands, right, left } = rig();
  const sleeve = hands.group.getObjectByName('left-forearm');
  const grain = right.material.map, cloth = sleeve.material.map;
  assert.equal(grain, left.material.bumpMap);
  assert.equal(cloth, sleeve.material.bumpMap);
  assert.notEqual(grain, cloth);
  const releases = [0, 0];
  for (const [i, texture] of [grain, cloth].entries()) {
    texture.addEventListener('dispose', () => { releases[i]++; });
  }
  disposeTree(hands.group);
  assert.deepEqual(releases, [1, 1]);
});
