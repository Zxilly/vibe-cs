import assert from 'node:assert/strict';
import test from 'node:test';
import { Matrix4, Texture, Vector3 } from 'three';
import { ContactShadows } from '../src/renderer/contactShadows.ts';

function instance(shadows, index) {
  const matrix = new Matrix4();
  shadows.getMatrixAt(index, matrix);
  return {
    center: new Vector3().setFromMatrixPosition(matrix),
    size: new Vector3().setFromMatrixScale(matrix),
  };
}

test('model boots rotate with heading and the body projection shortens on crouch', () => {
  const shadows = new ContactShadows(new Texture());
  const actor = { position: new Vector3(10, 2, 3), rotation: { y: Math.PI / 2 }, usesModel: true };
  const player = { alive: true, isDucking: false };
  const sun = new Vector3(0, 1, 1);
  const sync = () => shadows.sync([player], [actor], 0.01, sun);
  sync();
  assert.equal(shadows.count, 3);
  assert.equal(shadows.castShadow, false);
  assert.equal(shadows.material.depthWrite, false);
  assert.ok(instance(shadows, 1).center.distanceTo(new Vector3(9.905, 2.004, 2.855)) < 1e-5);
  assert.ok(instance(shadows, 2).center.distanceTo(new Vector3(10.065, 2.004, 3.115)) < 1e-5);
  const standing = instance(shadows, 0);
  assert.ok(standing.center.z < actor.position.z);
  player.isDucking = true;
  sync();
  assert.ok(instance(shadows, 0).size.x < standing.size.x);
  actor.usesModel = false;
  sync();
  assert.ok(instance(shadows, 1).center.distanceTo(new Vector3(10.05, 2.004, 2.96)) < 1e-5);
});

test('seeks and floor changes replace the entire visible contact set, even with pooled actors', () => {
  const shadows = new ContactShadows(new Texture());
  const actors = [1, 2].map(y => ({ position: new Vector3(0, y, 0), rotation: { y: 0 }, usesModel: true }));
  const sun = new Vector3(0, 1, 0);
  const sync = players => shadows.sync(players, actors, 0.005, sun);
  sync([{ alive: true }, { alive: true }]);
  assert.equal(shadows.count, 6);
  actors[0].position.set(4, 0.5, -2);
  sync([{ alive: false }]);
  assert.equal(shadows.count, 1);
  assert.ok(instance(shadows, 0).center.distanceTo(new Vector3(4, 0.502, -2)) < 1e-5);
  sync([]);
  assert.equal(shadows.count, 0);
  assert.equal(shadows.visible, false);
  sync([{ alive: true }]);
  assert.equal(shadows.count, 3);
  assert.equal(shadows.visible, true);
});
