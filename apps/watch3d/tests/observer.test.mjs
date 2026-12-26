import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { PerspectiveCamera, Vector3 } from 'three';
import { lineup, playerForNumber, teamRoster } from '../src/cstv/lineup.ts';
import { radarMap } from '../src/cstv/radar.ts';
import { setWeaponCamera } from '../src/renderer/viewmodel/camera.ts';

function close(actual, expected) {
  assert.ok(Math.abs(actual - expected) < 1e-6, `${actual} ≠ ${expected}`);
}

// Read the resulting projection so forgetting to refresh it after a resize also fails.
function horizontalFov(camera) {
  return Math.atan(1 / camera.projectionMatrix.elements[0]) * 360 / Math.PI;
}

const profile = { left: true, x: -.5, y: 1, z: -2, fov: 65 };

test('POV uses Source inches and mirrors both the grip and the camera on manual hand overrides', () => {
  const camera = new PerspectiveCamera();
  for (const left of [false, true]) {
    let previous;
    for (const view of ['player', 'right', 'left', 'player']) {
      const side = setWeaponCamera(camera, 4 / 3, view, { ...profile, left });
      assert.equal(side, (view === 'player' ? left : view === 'left') ? -1 : 1);
      close(camera.position.x, side * .0762);
      close(camera.position.y, .0127);
      close(camera.position.z, .0254);
      close(horizontalFov(camera), 65);
      camera.updateMatrixWorld();
      const grip = new Vector3(side * .159, -.201, -.314).project(camera);
      if (previous) {
        close(grip.x * side, previous.x);
        close(grip.y, previous.y);
        close(grip.z, previous.z);
      }
      previous = grip.multiply(new Vector3(side, 1, 1));
    }
  }
});

test('weapon FOV tracks the recorded 4:3 projection on widescreens and keeps the grip in portrait splits', () => {
  const camera = new PerspectiveCamera();
  for (const fov of [54, 60, 68]) {
    setWeaponCamera(camera, 4 / 3, 'player', { ...profile, fov });
    close(horizontalFov(camera), fov);
    setWeaponCamera(camera, 16 / 9, 'player', { ...profile, fov });
    close(camera.projectionMatrix.elements[5], 4 / 3 / Math.tan(fov * Math.PI / 360));
    assert.ok(horizontalFov(camera) > fov);
    setWeaponCamera(camera, 9 / 16, 'player', { ...profile, fov });
    close(horizontalFov(camera), 54);
    assert.ok(camera.projectionMatrix.elements.every(Number.isFinite));
  }
});

test('missing or invalid viewmodel data cannot leave a previous player’s offset or FOV behind', () => {
  const camera = new PerspectiveCamera();
  for (const bad of [{ x: -2.51 }, { y: 2.01 }, { z: -2.01 }, { x: NaN }, { z: Infinity }]) {
    setWeaponCamera(camera, 4 / 3, 'player', profile);
    setWeaponCamera(camera, 4 / 3, 'player', { ...profile, ...bad });
    assert.equal(camera.position.length(), 0);
    close(horizontalFov(camera), 65);
  }
  for (const fov of [0, 53, 69, NaN, Infinity]) {
    setWeaponCamera(camera, 4 / 3, 'player', { ...profile, fov });
    close(horizontalFov(camera), 68);
    close(camera.position.x, -.0762);
  }
  assert.equal(setWeaponCamera(camera, 4 / 3, 'player'), 1);
  close(horizontalFov(camera), 68);
  assert.equal(camera.position.length(), 0);
});

test('radar centers wide and tall navigation masks with north up and the same scale on both axes', () => {
  for (const [right, top, x, y] of [[300, 0, 32, 144], [100, 200, 144, 32]]) {
    const map = radarMap([-100, -200, right, top, -500, 100]);
    close(map.x, x);
    close(map.y, y);
    close(map.scale, 1.12);
    const [west, north] = map.point({ x: -100, y: top, z: 100 });
    const [east, south] = map.point({ x: right, y: -200, z: -500 });
    close(west, x);
    close(north, y);
    close(east, 512 - x);
    close(south, 512 - y);
    close(east - west, map.width);
    close(south - north, map.height);
  }
});

test('map overviews place players and sites at the original radar coordinates', () => {
  const { maps } = JSON.parse(readFileSync(new URL('../public/maps/manifest.json', import.meta.url)));
  const { navMaskBounds, radarPos } = maps.find(m => m.id === 'de_inferno');
  const map = radarMap(navMaskBounds, radarPos);
  const [x, y] = map.point({ x: 1449.1781, y: 1233.7074, z: 176 });
  // 212 px radar, 4 px inset in the 720p observer recording.
  assert.equal(Math.round(4 + x * 212 / 512), 153);
  assert.equal(Math.round(4 + y * 212 / 512), 115);
  const [left, , , top] = navMaskBounds;
  const [u, v] = map.point({ x: left, y: top, z: 0 });
  close(u, map.x);
  close(v, map.y);
});

test('without an overview, each navigation mask is centered consistently across floors', () => {
  const { maps } = JSON.parse(readFileSync(new URL('../public/maps/manifest.json', import.meta.url)));
  for (const { navMaskBounds, navMaskUrl } of maps) {
    assert.ok(navMaskUrl);
    const [left, bottom, right, top, low, high] = navMaskBounds;
    const map = radarMap(navMaskBounds);
    assert.ok(map.width > 0 && map.height > 0 && high > low);
    close(Math.max(map.width, map.height), 448);
    for (const z of [low, high]) {
      const [x, y] = map.point({ x: (left + right) / 2, y: (bottom + top) / 2, z });
      close(x, 256);
      close(y, 256);
    }
  }
});

test('scoreboard and observer keys agree through deaths, reordered packets and a side swap', () => {
  const players = Object.freeze([27, 18, 6, 1, 19, 2, 14, 5, 21, 16].map(slot => ({
    slot, id: String(slot), team: slot % 2 ? 'CT' : 'T', alive: true,
  })));
  const deaths = players.toReversed().map(p => ({ ...p, alive: p.slot > 6 }));
  const swap = deaths.map(p => ({ ...p, team: p.team === 'T' ? 'CT' : 'T' }));
  const odd = [1, 5, 19, 21, 27], even = [2, 6, 14, 16, 18];
  for (const frame of [players, deaths, swap]) {
    const ct = lineup(frame, 'CT'), t = lineup(frame, 'T');
    assert.deepEqual(ct.map(s => s.player.slot), frame === swap ? even : odd);
    assert.deepEqual(t.map(s => s.player.slot), frame === swap ? odd : even);
    const slots = [...ct, ...t];
    assert.deepEqual(slots.map(s => s.key), [1, 2, 3, 4, 5, 6, 7, 8, 9, 0]);
    for (const { player, key } of slots) assert.equal(playerForNumber(frame, key), player);
  }
});

test('partial and oversized teams neither wrap into the other side nor bind invalid numbers', () => {
  const players = [11, 9, 7, 5, 3, 1].map(slot => ({ slot, team: 'T' }));
  assert.deepEqual(teamRoster(players, 'T').map(s => s.player.slot), [1, 3, 5, 7, 9, 11]);
  assert.deepEqual(teamRoster(players, 'T').map(s => s.key), [6, 7, 8, 9, 0, undefined]);
  assert.deepEqual(lineup(players, 'T').map(s => s.player.slot), [1, 3, 5, 7, 9]);
  assert.equal(playerForNumber(players, 0).slot, 9);
  for (const digit of [-1, 1, 5, 6.5, 10, NaN]) assert.equal(playerForNumber(players, digit), undefined);
  assert.equal(playerForNumber(players.slice(0, 4), 0), undefined);
  assert.equal(playerForNumber([], 1), undefined);
});
