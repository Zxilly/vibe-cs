import assert from 'node:assert/strict';
import test from 'node:test';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { ALL_HEIGHTS } from '../src/renderer/floors.ts';
import { RoundTracks } from '../src/renderer/roundTracks.ts';

const point = (x, z = 0) => ({ x, y: 100, z });
const player = (x, z, alive = true) => ({ id: 'a', position: point(x, z), team: 'CT', alive });
const grenade = (x, z) => ({ id: 'g', throwerTeam: 'T', position: point(x, z) });
const frame = (tick, players, grenades = [], score = {}) => ({
  tick, tickRate: 10, matchTimeSec: tick / 10, players, grenades,
  score: { mapName: 'de_nuke', roundNumber: 1, roundPhase: 'live', ...score },
});
const coords = paths => paths.map(p => p.points.map(v => v.x));

test('a forward seek records a complete intervening throw and a backwards seek erases the future', () => {
  const timeline = new FrameTimeline();
  const tracks = new RoundTracks();
  for (let i = 0; i <= 5; i++) {
    timeline.push(frame(i, [player(i * 20)], i === 0 || i === 5 ? [] : [grenade(i * 60, 100 - (i - 2) ** 2 * 20)]));
  }
  const show = sec => tracks.advance(timeline.atTime(sec), timeline, ALL_HEIGHTS);
  show(0);
  show(.5);
  assert.deepEqual(coords(tracks.throws), [[60, 120, 180, 240]]);
  assert.deepEqual(coords(tracks.movement), [[0, 20, 40, 60, 80, 100]]);
  assert.equal(tracks.throws[0].team, 'T');
  assert.equal(tracks.throws[0].points[1].z, 100);
  show(.25);
  show(.25);
  assert.deepEqual(coords(tracks.throws), [[60, 120]]);
  assert.deepEqual(coords(tracks.movement), [[0, 20, 40]]);
  show(.5);
  assert.deepEqual(coords(tracks.throws), [[60, 120, 180, 240]]);
});

test('switching floors while paused preserves breaks when a path left and re-entered the slice', () => {
  const timeline = new FrameTimeline();
  const tracks = new RoundTracks();
  for (let i = 0; i < 5; i++) {
    const z = i === 2 ? 5 : -5;
    timeline.push(frame(i, [player(i * 20, z)], [grenade(i * 60, z)]));
  }
  tracks.advance(timeline.last, timeline, { minZ: -Infinity, maxZ: 0 });
  assert.deepEqual(coords(tracks.movement), [[0, 20], [60, 80]]);
  assert.deepEqual(coords(tracks.throws), [[0, 60], [180, 240]]);
  tracks.advance(timeline.last, timeline, ALL_HEIGHTS);
  assert.deepEqual(coords(tracks.movement), [[0, 20, 40, 60, 80]]);
  assert.deepEqual(coords(tracks.throws), [[0, 60, 120, 180, 240]]);
});

test('death remains at the first dead sample, with no joining across a respawn, teleport or missing player', () => {
  const tracks = new RoundTracks();
  const push = f => tracks.advance(f, undefined, ALL_HEIGHTS);
  push(frame(0, [player(0)]));
  push(frame(1, [player(20)]));
  push(frame(2, [player(30, 0, false)]));
  push(frame(3, [player(240, 0, false)]));
  assert.deepEqual(tracks.deaths.get('a'), { team: 'CT', position: point(30) });
  push(frame(4, [player(40)]));
  push(frame(5, [player(900)]));
  push(frame(6, []));
  push(frame(7, [player(940)]));
  assert.equal(tracks.deaths.size, 0);
  assert.deepEqual(coords(tracks.movement), [[0, 20], [40], [900], [940]]);
  tracks.clear();
  assert.deepEqual(tracks.movement, []);
});

test('warmup does not bleed into round one, the plant preserves paths, new rounds and maps reset them', () => {
  const timeline = new FrameTimeline();
  const tracks = new RoundTracks();
  const show = (i, score) => {
    timeline.push(frame(i, [player(20 * i)], [], score));
    tracks.advance(timeline.last, timeline, ALL_HEIGHTS);
  };
  show(0, { roundPhase: 'warmup' });
  show(1, { roundPhase: 'freezetime' });
  show(2);
  show(3, { roundPhase: 'bomb_planted' });
  assert.deepEqual(coords(tracks.movement), [[20, 40, 60]]);
  show(4, { roundNumber: 2 });
  assert.deepEqual(coords(tracks.movement), [[80]]);
  show(5, { roundNumber: 2, mapName: 'de_mirage' });
  assert.deepEqual(coords(tracks.movement), [[100]]);
});

test('skipping a match restart drops the old round and keeps the team of a late-resolved thrower', () => {
  const tracks = new RoundTracks();
  const timeline = new FrameTimeline();
  timeline.push(frame(0, [player(0)]));
  tracks.advance(timeline.last, timeline, ALL_HEIGHTS);
  timeline.push(frame(1, [player(20)], [], { roundPhase: 'warmup' }));
  timeline.push(frame(2, [player(40)], [{ ...grenade(80, 80), throwerTeam: undefined }]));
  timeline.push(frame(3, [player(60)], [grenade(120, 90)]));
  tracks.advance(timeline.last, timeline, ALL_HEIGHTS);
  assert.deepEqual(coords(tracks.movement), [[40, 60]]);
  assert.deepEqual(coords(tracks.throws), [[80, 120]]);
  assert.equal(tracks.throws[0].team, 'T');
});
