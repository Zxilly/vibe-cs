import assert from 'node:assert/strict';
import test from 'node:test';
import { PerspectiveCamera, Vector3 } from 'three';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { itemKey } from '../src/renderer/itemKey.ts';
import { aimThroughEyes, PlayerPov } from '../src/renderer/playerPov.ts';
import { weaponName } from '../src/renderer/weaponName.ts';

const map = {
  scale: 0.005,
  source2ToSandbox({x, y, z}, out) { return out.set(x, z, -y).multiplyScalar(this.scale); },
  sandboxToSource2({x, y, z}) { return new Vector3(x, -z, y).divideScalar(this.scale); },
};
const player = { id: '1', alive: true, pitch: 0, yaw: 0, position: { x: 15, y: 22, z: 108 } };

test('the reticle follows Source yaw and pitch at the recorded eye position', () => {
  const camera = new PerspectiveCamera(42, 16 / 9, 0.04, 180);
  for (const [yaw, pitch, x, y, z] of [[0, 0, 1, 0, 0], [90, 0, 0, 0, -1], [-90, 45, 0, -1, 1], [180, -45, -1, 1, 0]]) {
    aimThroughEyes(camera, map, { ...player, yaw, pitch, eyeHeight: 53.75 });
    const eye = map.sandboxToSource2(camera.position);
    assert.ok(eye.distanceTo(new Vector3(15, 22, 161.75)) < 1e-6);
    const forward = camera.getWorldDirection(new Vector3());
    assert.ok(forward.distanceTo(new Vector3(x, y, z).normalize()) < 1e-6);
  }
});

test('crouch fallback and scope zoom use Source units, preserving a 4:3 horizontal FOV', () => {
  const camera = new PerspectiveCamera(42, 4 / 3);
  for (const [isDucking, fov] of [[true, 40], [false, undefined]]) {
    aimThroughEyes(camera, map, { ...player, isDucking, fov });
    assert.ok(Math.abs(map.sandboxToSource2(camera.position).z - (isDucking ? 154 : 172)) < 1e-6);
    assert.ok(Math.abs(2 * Math.atan(1 / camera.projectionMatrix.elements[0]) * 180 / Math.PI - (fov ?? 90)) < 1e-6);
    assert.equal(camera.near, map.scale * 3);
  }
});

test('direct seek, skipped death tick, backwards seek, respawn and switching players isolate poses', () => {
  const timeline = new FrameTimeline();
  const second = { ...player, id: '2', yaw: 60 };
  const frame = (t, p, roundNumber = 1) => ({
    tick: t * 64, tickRate: 64, matchTimeSec: t, players: p ? [p, second] : [second], score: { roundNumber },
  });
  const entered = frame(0, player);
  const peek = frame(1, { ...player, yaw: 90 });
  const death = frame(1.5, { ...player, alive: false, yaw: -70 });
  const missing = frame(33);
  const next = frame(35, undefined, 2);
  const spawned = frame(38, { ...player, yaw: 170 }, 2);
  for (const f of [entered, peek, death, missing, next, spawned]) timeline.push(f);

  const pov = new PlayerPov('1');
  assert.equal(pov.sample(missing, timeline).yaw, 90);
  assert.equal(pov.sample(entered, timeline).yaw, 0);
  // A long forward seek crosses both the last view change and the death.
  assert.equal(pov.sample(missing, timeline).yaw, 90);
  assert.equal(pov.sample(entered, timeline).yaw, 0);
  assert.equal(pov.sample(death, timeline).yaw, 90);
  assert.equal(pov.sample(missing, timeline).yaw, 90);
  assert.equal(new PlayerPov('2').sample(missing, timeline).yaw, 60);
  assert.equal(pov.sample(next, timeline), undefined);
  assert.equal(pov.sample(spawned, timeline).yaw, 170);
  assert.equal(pov.sample(null, timeline), undefined);
  assert.equal(pov.sample(death), death.players[0]);
  const afterSeek = new FrameTimeline();
  afterSeek.push(death);
  assert.equal(pov.sample(death, afterSeek), death.players[0]);
});

test('weapon names agree between inventory and death events', () => {
  for (const [event, inventory] of [
    ['weapon_usp_silencer', 'USP-S'], ['ak47', 'AK-47'], ['weapon_m4a1_silencer', 'M4A1-S'],
  ]) {
    assert.equal(weaponName(event), inventory);
    assert.equal(weaponName(inventory), inventory);
  }
  assert.equal(weaponName(''), '');
});

test('the HUD resolves the named knife from the demo item definition', () => {
  assert.equal(weaponName(itemKey('weapon_knife', 515)), 'Butterfly Knife');
  assert.equal(weaponName(itemKey('Knife', 507)), 'Karambit');
  assert.equal(weaponName('weapon_knife_m9_bayonet'), 'M9 Bayonet');
  assert.equal(weaponName('weapon_knife_unknown'), 'Knife');
});
