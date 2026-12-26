import test from 'node:test';
import assert from 'node:assert/strict';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { recentMoments, searchAnalysis } from '../src/cstv/moments.ts';
import { useWatchStore } from '../src/store/useWatchStore.ts';

function sample(tick, phase = 'live', killFeed = []) {
  return { tick, tickRate: 2, matchTimeSec: tick / 2, score: { roundNumber: 3, roundPhase: phase }, killFeed };
}

test('intervals skip earlier ticks and wrap, preserving exact-seek and replacement semantics', () => {
  const timeline = new FrameTimeline(2);
  const times = (a, b) => {
    const result = [];
    timeline.forEachBetween(a, b, frame => result.push(frame.tick));
    return result;
  };
  assert.deepEqual(times(0, 1), []);
  for (let i = 0; i < 13; i++) timeline.push(sample(i));
  const last = sample(12);
  timeline.push(last);
  assert.deepEqual(times(-Infinity, 100), [8, 9, 10, 11, 12]);
  assert.deepEqual(times(4.5, 5.5), [10, 11]);
  assert.deepEqual(times(5, 5), []);
  assert.equal(timeline.atTime(1).tick, 8);
  assert.equal(timeline.atTime(6), last);
  assert.equal(timeline.atTick(11).tick, 11);
});

test('search finds round starts and unique buffered kills, without spoilers or expired events', () => {
  const timeline = new FrameTimeline(2);
  const kill = { id: 'k', tick: 3, attackerName: 'donk', victimName: 'jL', weapon: 'ak47', headshot: true };
  const players = [{ name: 'donk', team: 'T' }];
  timeline.push(sample(1, 'freezetime'));
  timeline.push(sample(2));
  for (const i of [3, 4]) timeline.push(sample(i, 'live', [kill]));
  assert.deepEqual(recentMoments(timeline, 1), [{ round: 3, time: 1 }]);
  const moments = recentMoments(timeline, 2);
  assert.equal(moments.length, 2);
  assert.equal(searchAnalysis(players, moments, 'DONK')[0].kind, 'player');
  assert.equal(searchAnalysis(players, moments, 'jL hs r3')[0].time, 1.5);
  assert.equal(searchAnalysis(players, moments, '开局')[0].time, 1);
  assert.equal(searchAnalysis(players, moments, '爆头 ak47')[0].kill, kill);
  timeline.push(sample(8, 'live', [kill]));
  assert.deepEqual(recentMoments(timeline, 4), []);
});

test('selecting a player enables movement and a new signal releases the previous player', () => {
  const state = useWatchStore.getState;
  state().connect({ data: 'a', video: null, auto: false });
  state().toggleTrails();
  state().selectPlayer('a1');
  assert.equal(state().showTrails, true);
  state().connect({ data: 'a', video: null, auto: false });
  assert.equal(state().selectedPlayerId, 'a1');
  state().connect({ data: 'b', video: null, auto: false });
  assert.equal(state().selectedPlayerId, null);
});
