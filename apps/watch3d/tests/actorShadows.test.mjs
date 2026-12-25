import assert from 'node:assert/strict';
import test from 'node:test';
import { DirectionalLight, Vector3 } from 'three/webgpu';
import { ActorShadows } from '../src/renderer/actorShadows.ts';
import { ACTOR_SHADOW_LAYER, MAP_SHADOW_LAYER, configureShadow } from '../src/renderer/quality.ts';

const scale = 0.0046;

function setup(t) {
  const key = new DirectionalLight();
  key.position.set(-7, 15, -6);
  key.shadow.autoUpdate = false;
  Object.assign(key.shadow.camera, { near: 0.2, far: 36 });
  configureShadow(key.shadow, 'high', false);
  key.shadow.needsUpdate = false;
  const actors = [
    { position: new Vector3(-7.1, 0.6, 4) },
    { position: new Vector3(6.1, 2.8, -5) },
    { position: new Vector3(100, 100, 100) }, // Inactive pooled operator.
  ];
  const shadows = new ActorShadows(key);
  t.after(() => shadows.dispose());
  const { sun } = shadows;
  const sync = (count, changed = false) => shadows.sync(key, actors, count, scale, changed);
  return { key, actors, sun, shadow: sun.shadow, sync };
}

test('only world and player casters enter their respective shadow cameras and both mask the key', t => {
  const { key, sun, shadow } = setup(t);
  assert.notEqual(MAP_SHADOW_LAYER, ACTOR_SHADOW_LAYER);
  assert.equal(key.shadow.camera.layers.mask, 1 << MAP_SHADOW_LAYER);
  assert.equal(shadow.camera.layers.mask, 1 << ACTOR_SHADOW_LAYER);
  assert.equal(sun.parent, null);
  assert.equal(sun.castShadow, true);
  assert.equal(shadow.autoUpdate, false);
  const lights = new Set();
  key.shadow.shadowNode.traverse(node => { if (node.isShadowNode) lights.add(node.light); });
  assert.equal(key.shadow.shadowNode.method, 'min');
  assert.deepEqual(lights, new Set([key, sun]));
});

test('a paused pose reuses depth, a changed pose redraws only players and an empty slice clears once', t => {
  const { key, shadow, sync } = setup(t);
  sync(2);
  assert.equal(shadow.needsUpdate, true);
  shadow.needsUpdate = false; // Three clears this flag after drawing the depth map.
  sync(2);
  assert.equal(shadow.needsUpdate, false);
  sync(2, true);
  assert.equal(shadow.needsUpdate, true);
  shadow.needsUpdate = false;
  sync(0);
  assert.equal(shadow.needsUpdate, true);
  shadow.needsUpdate = false;
  sync(0);
  assert.equal(shadow.needsUpdate, false);
  sync(1);
  assert.equal(shadow.needsUpdate, true);
  assert.equal(key.shadow.needsUpdate, false);
});

test('light-space crop includes active bodies, rifles and lower receivers while ignoring pooled actors', t => {
  const { actors, sun, shadow, sync } = setup(t);
  const { camera } = shadow;
  sync(2);
  for (const actor of actors.slice(0, 2)) {
    for (const dx of [-60, 60]) {
      const muzzle = actor.position.clone().add(new Vector3(dx, 72, 0).multiplyScalar(scale));
      const receiver = muzzle.clone().addScaledVector(sun.position, -2 / sun.position.y);
      for (const point of [actor.position, muzzle, receiver]) {
        const p = point.clone().project(camera);
        assert.ok(Math.abs(p.x) < 1 && Math.abs(p.y) < 1 && Math.abs(p.z) < 1);
      }
    }
  }
  const wide = Math.max(camera.right - camera.left, camera.top - camera.bottom);
  assert.ok(wide > 3 && wide < 24);
  sync(1);
  assert.equal(camera.right - camera.left, 3);
  assert.equal(camera.top - camera.bottom, 3);
  assert.ok(Math.abs(actors[1].position.clone().project(camera).x) > 1);
});

test('quality changes resize and snap the crop mid-frame even for stationary players', t => {
  const { key, shadow, sync } = setup(t);
  sync(2);
  for (const [quality, mobile, size] of [
    ['low', false, 512], ['ultra', false, 2048], ['high', true, 768], ['high', false, 1536],
  ]) {
    shadow.needsUpdate = false;
    configureShadow(key.shadow, quality, mobile);
    sync(2);
    assert.equal(shadow.needsUpdate, true);
    assert.deepEqual(shadow.mapSize.toArray(), [size, size]);
    const { left, right, top, bottom, near, far } = shadow.camera;
    for (const pixel of [left * size / (right - left), bottom * size / (top - bottom)]) {
      assert.ok(Math.abs(pixel - Math.round(pixel)) < 1e-8);
    }
    assert.ok(shadow.normalBias > 0 && shadow.normalBias <= 2 * scale);
    assert.equal(shadow.bias, -0.5 * shadow.normalBias / (far - near));
    shadow.needsUpdate = false;
    sync(2);
    assert.equal(shadow.needsUpdate, false);
  }
});

test('changing map sunlight reorients the player projection before the next actor update', t => {
  const { key, sun, shadow, actors, sync } = setup(t);
  sync(1);
  const camera = shadow.camera;
  const before = camera.matrixWorldInverse.clone();
  shadow.needsUpdate = false;
  key.position.set(5, 15, 8);
  sync(1);
  assert.equal(shadow.needsUpdate, true);
  assert.ok(sun.position.equals(key.position));
  assert.ok(!camera.matrixWorldInverse.equals(before));
  assert.deepEqual([camera.near, camera.far], [0.2, 36]);
  const center = actors[0].position.clone().project(camera);
  assert.ok(Math.abs(center.x) <= 1 / shadow.mapSize.x && Math.abs(center.y) <= 1 / shadow.mapSize.y);
});
