import assert from 'node:assert/strict';
import test from 'node:test';
import { DynamicDrawUsage, Texture, Vector3 } from 'three';
import { ContactShadows } from '../src/renderer/contactShadows.ts';

function quad(shadows, index) {
  const positions = shadows.geometry.getAttribute('position');
  const corner = i => new Vector3().fromBufferAttribute(positions, index * 4 + i);
  return {
    center: corner(0).lerp(corner(3), 0.5),
    length: corner(1).distanceTo(corner(0)),
    width: corner(2).distanceTo(corner(0)),
  };
}

test('model boots rotate with heading and the body projection shortens on crouch', () => {
  const shadows = new ContactShadows(new Texture());
  const actor = { position: new Vector3(10, 2, 3), rotation: { y: Math.PI / 2 }, usesModel: true };
  const player = { alive: true, isDucking: false };
  const sun = new Vector3(0, 1, 1);
  const sync = () => shadows.sync([player], [actor], 0.01, sun);
  sync();
  assert.equal(shadows.geometry.drawRange.count, 18);
  assert.equal(shadows.castShadow, false);
  assert.equal(shadows.material.depthWrite, false);
  assert.ok(quad(shadows, 1).center.distanceTo(new Vector3(9.905, 2.004, 2.855)) < 1e-5);
  assert.ok(quad(shadows, 2).center.distanceTo(new Vector3(10.065, 2.004, 3.115)) < 1e-5);
  const standing = quad(shadows, 0);
  assert.ok(standing.center.z < actor.position.z);
  assert.ok(Math.abs(standing.width - 0.34) < 1e-5);
  player.isDucking = true;
  sync();
  assert.ok(quad(shadows, 0).length < standing.length);
  // The sun-facing edge stays fixed as the far edge pulls in.
  assert.deepEqual(shadows.geometry.attributes.position.updateRanges, [
    { start: 3, count: 3 }, { start: 9, count: 3 },
  ]);
  actor.usesModel = false;
  sync();
  assert.ok(quad(shadows, 1).center.distanceTo(new Vector3(10.05, 2.004, 2.96)) < 1e-5);
});

test('seeks and floor changes replace the entire visible contact set, even with pooled actors', () => {
  const shadows = new ContactShadows(new Texture());
  const actors = [1, 2].map(y => ({ position: new Vector3(0, y, 0), rotation: { y: 0 }, usesModel: true }));
  const sun = new Vector3(0, 1, 0);
  const sync = players => shadows.sync(players, actors, 0.005, sun);
  const { position } = shadows.geometry.attributes;
  sync([{ alive: true }, { alive: true }]);
  assert.equal(shadows.geometry.drawRange.count, 36);
  actors[0].position.set(4, 0.5, -2);
  sync([{ alive: false }]);
  assert.equal(shadows.geometry.drawRange.count, 6);
  assert.deepEqual(position.updateRanges, [{ start: 0, count: 12 }]);
  assert.ok(quad(shadows, 0).center.distanceTo(new Vector3(4, 0.502, -2)) < 1e-5);
  sync([]);
  assert.equal(shadows.geometry.drawRange.count, 0);
  assert.deepEqual(position.updateRanges, []);
  assert.equal(shadows.visible, false);
  sync([{ alive: false }]);
  assert.deepEqual(position.updateRanges, [{ start: 0, count: 12 }]);
  sync([{ alive: true }]);
  assert.equal(shadows.geometry.drawRange.count, 18);
  assert.equal(shadows.visible, true);
});

test('fixed UVs and upward triangles only stream contiguous changes to visible positions', () => {
  const shadows = new ContactShadows(new Texture());
  const actors = Array.from({ length: 10 }, (_, x) => ({
    position: new Vector3(x, 0, 0), rotation: { y: 0.123 }, usesModel: true,
  }));
  const players = actors.map(() => ({ alive: true }));
  const sync = () => shadows.sync(players, actors, 0.0031, new Vector3(2, 5, -3));
  const { position, uv } = shadows.geometry.attributes;
  const { index } = shadows.geometry;
  assert.equal(position.count, 192 * 4);
  assert.notEqual(position.usage, DynamicDrawUsage);
  assert.deepEqual([...uv.array.slice(0, 8)], [0, 1, 1, 1, 0, 0, 1, 0]);
  assert.deepEqual([...index.array.slice(0, 6)], [0, 2, 1, 2, 3, 1]);
  sync();
  assert.deepEqual(position.updateRanges, [{ start: 0, count: 360 }]);
  const point = i => new Vector3().fromBufferAttribute(position, index.getX(i));
  assert.ok(point(1).sub(point(0)).cross(point(2).sub(point(0))).y > 0);
  const version = position.version;
  sync();
  assert.equal(position.version, version);
  assert.deepEqual(position.updateRanges, []);
  for (const i of [1, 2, 7]) actors[i].position.x += 0.1;
  sync();
  assert.deepEqual(position.updateRanges, [{ start: 36, count: 72 }, { start: 252, count: 36 }]);
  assert.equal(position.version, version + 1);
  assert.equal(uv.version, 0);
  assert.equal(index.version, 0);
});
