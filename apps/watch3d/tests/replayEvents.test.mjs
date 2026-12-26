import test from 'node:test';
import assert from 'node:assert/strict';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { replayEvents } from '../src/cstv/replayEvents.ts';

const players = [{ id: 'a', name: 'iM', team: 'CT' }, { id: 'b', name: 'molodoy', team: 'T' }];
const kill = {
  id: 'k', tick: 4, attackerName: 'iM', attackerTeam: 'CT',
  victimName: 'molodoy', victimTeam: 'T', weapon: 'm4a1', headshot: true,
};
const smoke = { id: 's', type: 'smoke', throwerName: 'iM', throwerTeam: 'CT' };

function sample(tick, extra = {}) {
  return {
    tick, tickRate: 2, matchTimeSec: tick / 2, players, grenades: [], smokes: [],
    score: { roundNumber: 2, roundPhase: 'live' }, ...extra,
  };
}

test('one incremental index for cards and markers, with immutable, spoiler-free snapshots on seek', () => {
  const timeline = new FrameTimeline();
  const read = timeline.forEachBetween.bind(timeline);
  let reads = 0;
  timeline.forEachBetween = (from, to, visit) => read(from, to, frame => { reads++; visit(frame); });
  timeline.push(sample(1, { grenades: [smoke] }));
  timeline.push(sample(2, { smokes: [{ id: 's' }] }));
  timeline.push(sample(3, { smokes: [{ id: 's' }] }));
  for (const i of [4, 5, 6]) timeline.push(sample(i, { killFeed: [kill] }));
  assert.deepEqual(replayEvents(timeline, 0.9), []);
  const first = replayEvents(timeline, 1);
  assert.equal(first[0].thrownAt, 0.5);
  assert.equal(first[0].playerId, 'a');
  const all = replayEvents(timeline, 3);
  assert.equal(all[1].victimId, 'b');
  assert.equal(all[1].kill, kill);
  assert.deepEqual(all.map(e => e.time), [1, 2]);
  assert.equal(replayEvents(timeline, 3), all);
  assert.deepEqual(replayEvents(timeline, 1.9), first);
  assert.deepEqual(replayEvents(timeline, 0.9), []);
  assert.equal(first.length, 1);
  assert.equal(reads, 6);
});

test('only observed detonations count, and ambiguous names do not pick an arbitrary POV', () => {
  const timeline = new FrameTimeline();
  timeline.push(sample(1, { grenades: [smoke] }));
  timeline.push(sample(2, { smokes: [{ id: 'other' }] }));
  timeline.push(sample(3, { score: { roundNumber: 3, roundPhase: 'live' }, smokes: [{ id: 's' }] }));
  timeline.push(sample(4, {
    players: [...players, { ...players[1], id: 'c' }], killFeed: [kill],
    grenades: [{ ...smoke, id: 'b', type: 'he', detonated: true }],
  }));
  const events = replayEvents(timeline, 2);
  assert.equal(events.length, 2);
  assert.equal(events[0].victimId, undefined);
  assert.equal(events[1].type, 'he');
});

test('flash and fire landings use the original thrower and never appear while still in flight', () => {
  const timeline = new FrameTimeline();
  const grenades = ['flash', 'molotov', 'incendiary'].map(type => ({ ...smoke, id: type, type }));
  timeline.push(sample(1, { grenades }));
  timeline.push(sample(2, { grenades: grenades.map(({ id, type }) => ({ id, type, detonated: true })) }));
  assert.equal(replayEvents(timeline, 0.99).length, 0);
  const events = replayEvents(timeline, 1);
  assert.deepEqual(events.map(e => e.type), ['flash', 'molotov', 'incendiary']);
  assert.ok(events.every(e => e.thrownAt === 0.5 && e.time === 1 && e.playerId === 'a'));
});

test('expired data, replaced ticks, warmup and a new demo on the same timeline never leak', () => {
  const timeline = new FrameTimeline(1);
  timeline.push(sample(4, { killFeed: [kill] }));
  assert.equal(replayEvents(timeline, 2).length, 1);
  timeline.push(sample(4));
  assert.equal(replayEvents(timeline, 2).length, 0);
  timeline.push(sample(4, { killFeed: [kill] }));
  assert.equal(replayEvents(timeline, 2).length, 1);
  for (const i of [5, 6, 7]) {
    timeline.push(sample(i, { killFeed: [kill] }));
    assert.equal(replayEvents(timeline, i / 2).length, i < 7 ? 1 : 0);
  }
  timeline.clear();
  timeline.push(sample(4, { killFeed: [kill], score: { roundNumber: 1, roundPhase: 'warmup' } }));
  timeline.push(sample(5, { killFeed: [kill] }));
  assert.deepEqual(replayEvents(timeline, 2.5), []);
});
