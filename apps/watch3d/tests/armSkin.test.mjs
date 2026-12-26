import assert from 'node:assert/strict';
import test from 'node:test';
import {
  Bone, BufferGeometry, Float32BufferAttribute, Group, Matrix4, Skeleton, SkinnedMesh,
  Uint16BufferAttribute, Vector3,
} from 'three';
import { disposeTree } from '../src/renderer/resources.ts';
import { ArmSkin } from '../src/renderer/viewmodel/armSkin.ts';

// Like the supplied GLBs, both sides have one shared arm palette across
// three primitives. The hand has the same bind pose but a different index.
function rig(team) {
  const model = new Group(), root = new Group(), arms = new Group();
  root.name = 'ViewmodelRoot';
  arms.name = 'Arms';
  model.add(root, arms);
  const bones = Array.from({ length: team === 'T' ? 86 : 94 }, () => new Bone());
  const index = team === 'T' ? 2 : 3;
  bones[0].name = 'arm_root_motion';
  bones[index].name = 'arm_hand_R';
  if (team === 'CT') bones[2].name = 'arm_jiggle_hood';
  root.add(...bones);
  const skeleton = new Skeleton(bones);
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new Float32BufferAttribute([0, 0, 0], 3));
  geometry.setAttribute('skinIndex', new Uint16BufferAttribute([index, 0, 0, 0], 4));
  geometry.setAttribute('skinWeight', new Float32BufferAttribute([1, 0, 0, 0], 4));
  for (let i = 0; i < 3; i++) {
    const mesh = new SkinnedMesh(geometry);
    mesh.bind(skeleton, new Matrix4());
    arms.add(mesh);
  }
  const result = {
    model, arms, hand: bones[index], skeleton, released: 0, disposed: 0,
    dispose() { this.disposed++; disposeTree(model); },
  };
  geometry.addEventListener('dispose', () => result.released++);
  return result;
}

test('arm swaps reuse only the current weapon bones, retaining donor resources until pack teardown', async () => {
  const requests = [];
  const skins = new ArmSkin(async key => {
    const donor = rig(key === 'healthshot' ? 'CT' : 'T');
    requests.push(donor);
    return donor;
  });
  const first = rig('T'), next = rig('T');
  skins.update(first, 'T');
  assert.equal(requests.length, 0);
  skins.update(first, 'CT');
  skins.update(first, 'CT');
  await Promise.resolve();
  const [donor] = requests;
  assert.equal(donor.disposed, 1);
  assert.equal(donor.released, 0);
  assert.equal(first.arms.visible, false);
  assert.equal(donor.arms.parent, first.model);
  const mesh = donor.arms.children[0];
  first.hand.position.x = .25;
  first.model.updateMatrixWorld(true);
  assert.equal(mesh.applyBoneTransform(0, new Vector3()).x, .25);
  skins.update(next, 'CT');
  assert.equal(requests.length, 1);
  assert.equal(first.arms.visible, true);
  skins.release(first);
  first.dispose();
  assert.equal(donor.released, 0);
  assert.equal(donor.arms.parent, next.model);
  next.hand.position.x = -.5;
  next.model.updateMatrixWorld(true);
  assert.equal(mesh.applyBoneTransform(0, new Vector3()).x, -.5);
  skins.update(next, 'T');
  assert.equal(next.arms.visible, true);
  assert.equal(donor.arms.parent, null);
  assert.equal(donor.skeleton.bones.length, 0);
  skins.update(next, 'CT');
  skins.clear();
  assert.equal(donor.released, 1);
  assert.equal(next.released, 0);
  assert.equal(next.arms.visible, true);
  next.dispose();
});

test('a switch or teardown cancels the donor and never attaches a late decode', async () => {
  const pending = [];
  const skins = new ArmSkin((key, signal) => {
    const { promise, resolve } = Promise.withResolvers();
    pending.push({ key, signal, resolve });
    return promise;
  });
  const host = rig('CT');
  skins.update(host, 'T');
  skins.release(host);
  skins.update(host, 'T');
  skins.clear();
  assert.equal(pending.length, 2);
  for (const job of pending) {
    assert.equal(job.key, 'knife_t');
    assert.ok(job.signal.aborted);
    const donor = rig('T');
    job.resolve(donor);
    await Promise.resolve();
    assert.equal(donor.released, 1);
    assert.equal(host.arms.visible, true);
  }
  host.dispose();
});

test('an incompatible bind pose or an unrelated model keeps its original arms', async () => {
  const host = rig('T'), donor = rig('CT');
  const skins = new ArmSkin(async () => donor);
  host.skeleton.boneInverses[2].makeTranslation(.3, 0, 0);
  skins.update(host, 'CT');
  await Promise.resolve();
  assert.ok(host.arms.visible);
  assert.equal(donor.arms.parent, null);
  skins.update({ model: new Group() }, 'CT');
  skins.clear();
  assert.equal(donor.released, 1);
  host.dispose();
});
