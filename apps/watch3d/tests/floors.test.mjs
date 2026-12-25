import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { ALL_HEIGHTS, FloorTracker, floorAt, floorRange, lowerFootprint, sliceFrame } from '../src/renderer/floors.ts';
import { DirectorTracker } from '../src/renderer/DirectorTracker.ts';

const { maps } = JSON.parse(readFileSync(new URL('../public/maps/manifest.json', import.meta.url)));
const floors = maps.find(m => m.id === 'de_nuke').floors;
const point = z => ({ x: z + 495, y: 7, z });
const pos = z => ({ position: point(z) });

test('underground framing follows the lower walkable cells even below a second floor', () => {
  const mask = { width: 2, height: 2, data: new Uint8ClampedArray([
    0, 0, 0, 255, 255, 20, 250, 255,
    255, 170, 170, 255, 0, 0, 0, 255,
  ]) };
  assert.deepEqual(lowerFootprint(mask, [-100, 0, 100, 200, -750, -240], -495),
    [-224, -224, 324, 324]);
  mask.data[5] = 190;
  assert.equal(lowerFootprint(mask, [-100, 0, 100, 200, -750, -240], -495), undefined);
});

test('Nuke uses the overview boundary, including props below the nav mesh and airborne utility', () => {
  assert.equal(floorAt(floors, -495.01), 0);
  assert.equal(floorAt(floors, -495), 1);
  assert.deepEqual(floorRange(floors, 0), { minZ: -Infinity, maxZ: -495 });
  assert.deepEqual(floorRange(floors, 1), { minZ: -495, maxZ: Infinity });
  assert.equal(floorRange(floors, null), ALL_HEIGHTS);
});

test('stair jitter, pauses, losing the target, seeks and round changes', () => {
  const tracker = new FloorTracker();
  const track = (sec, z, roundNumber = 1) => tracker.track(floors,
    { score: { roundNumber }, matchTimeSec: sec }, z === undefined ? undefined : { id: 'p', ...pos(z) });
  assert.equal(track(12, -416), 1);
  assert.equal(track(12.1, -500), 1);
  assert.equal(track(12.2, -490), 1);
  assert.equal(track(12.3, -500), 1);
  assert.equal(track(12.3, -500), 1);
  assert.equal(track(12.61, -600), 0);
  assert.equal(track(12.9), 0);
  assert.equal(track(13.5), 0);
  assert.equal(track(13.8), null);
  assert.equal(track(10, -480), 1);
  assert.equal(track(24, -800), 0);
  assert.equal(track(24.1, -450, 2), 1);
  tracker.reset();
  assert.equal(track(24.1, -700, 2), 0);
});

test('changing observer targets reveals the next floor immediately on a paused frame', () => {
  const tracker = new FloorTracker();
  const frame = { score: { roundNumber: 1 }, matchTimeSec: 10 };
  assert.equal(tracker.track(floors, frame, { id: 'a', ...pos(-416) }), 1);
  assert.equal(tracker.track(floors, frame, { id: 'b', ...pos(-772) }), 0);
  assert.equal(tracker.track(floors, frame, { id: 'b', ...pos(-490) }), 0);
});

test('the director ignores a closer opponent behind a floor slab', () => {
  const players = [
    { id: 'a', alive: true, team: 'CT', ...pos(-416) },
    { id: 'b', alive: true, team: 'T', ...pos(-772) },
    { id: 'c', alive: true, team: 'T', position: { x: 700, y: 7, z: -416 } },
  ];
  const frame = { players, matchTimeSec: 10, score: {}, grenades: [], smokes: [], infernos: [] };
  assert.equal(new DirectorTracker().track(frame, floors).id, 'pair:a:c');
  assert.equal(new DirectorTracker().track(frame, []).id, 'pair:a:b');
});

test('slice all tactical passes together, including a mixed inferno and a bullet through the floor', () => {
  const frame = {
    players: [pos(-772), pos(-495)],
    smokes: [pos(-772), pos(-200)],
    infernos: [{ positions: [point(-600), point(-400)] }, { positions: [point(-480)] }],
    grenades: [{ ...pos(-705), trail: [-550, -480, -600, -650].map(point) }, pos(180)],
    tracers: [
      { start: point(-750), end: point(-400) }, { start: point(-421), end: point(-800) },
      { start: point(-495), end: point(-495) },
    ],
    bomb: pos(-720),
  };
  assert.equal(sliceFrame(frame, ALL_HEIGHTS), frame);
  const lower = sliceFrame(frame, floorRange(floors, 0));
  assert.deepEqual(lower.players, [pos(-772)]);
  assert.deepEqual(lower.smokes, [pos(-772)]);
  assert.deepEqual(lower.infernos, [{ positions: [point(-600)] }]);
  assert.deepEqual(lower.grenades, [{ ...pos(-705), trail: [-600, -650].map(point) }]);
  assert.deepEqual(lower.tracers, [
    { start: point(-750), end: point(-495) },
    { start: point(-495), end: point(-800) },
  ]);
  assert.equal(lower.bomb, frame.bomb);
  const upper = sliceFrame(frame, floorRange(floors, 1));
  assert.equal(upper.bomb, null);
  assert.equal(upper.tracers.length, 3);
  assert.deepEqual(upper.players, [pos(-495)]);
  assert.equal(frame.grenades[0].trail.length, 4);
});
