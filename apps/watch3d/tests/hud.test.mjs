import assert from 'node:assert/strict';
import test from 'node:test';
import { hudFeedback, HudLoadouts, originalOwner } from '../src/cstv/hud.ts';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { countdown, timecode } from '../src/sync/timecode.ts';

test('round timer includes the last partial second without moving the playhead ahead', () => {
  assert.equal(countdown(67.5625), '1:08');
  assert.equal(timecode(67.5625), '1:07');
  assert.equal(countdown(60), '1:00');
  assert.equal(countdown(1 / 64), '0:01');
  assert.equal(countdown(0), '0:00');
});

test('observer inventory assigns slots by actual weapon and preserves stacks', () => {
  const cache = new HudLoadouts();
  const items = [
    { name: 'weapon_flashbang', defindex: 43, quantity: 2 },
    { name: 'weapon_knife', defindex: 515, quantity: 1 },
    { name: 'weapon_c4', defindex: 49, quantity: 1 },
    { name: 'weapon_ak47', defindex: 7, quantity: 1 },
    { name: 'weapon_taser', defindex: 31, quantity: 1 },
    { name: 'weapon_glock', defindex: 4, quantity: 1 },
    { name: 'weapon_smokegrenade', defindex: 45, quantity: 0 },
  ];
  const first = cache.read(1, items);
  assert.deepEqual(first, [
    { key: 'ak47', slot: 1, quantity: 1 },
    { key: 'glock', slot: 2, quantity: 1 },
    { key: 'knife_butterfly', slot: 3, quantity: 1 },
    { key: 'taser', slot: 3, quantity: 1 },
    { key: 'flashbang', slot: 4, quantity: 2 },
    { key: 'c4', slot: 5, quantity: 1 },
  ]);
  cache.read(2, []);
  assert.equal(cache.read(1, structuredClone(items)), first);
  items[0].quantity--;
  const next = cache.read(1, items);
  assert.notEqual(first, next);
  assert.equal(first[4].quantity, 2);
  assert.equal(next[4].quantity, 1);
  items[1].defindex = 507;
  assert.equal(cache.read(1, items)[2].key, 'knife_karambit');
  assert.deepEqual(cache.read(1, []), []);
});

test('original owner keeps all Steam ID bits and ignores absent owners', () => {
  assert.equal(originalOwner(17825793, 114497073), '76561198074762801');
  assert.equal(originalOwner(17825793, -1), originalOwner(17825793, 0xffffffff));
  assert.equal(originalOwner(17825793, 0), undefined);
  assert.equal(originalOwner(undefined, 114497073), undefined);
});

test('hit and kill highlights are sampled at replay time for the current life only', () => {
  const timeline = new FrameTimeline();
  const frame = (tick, health, roundKills, round = 1) => ({
    tick, tickRate: 64, matchTimeSec: tick / 64, score: { roundNumber: round },
    players: [{ id: 'NiKo', health, alive: health > 0, roundKills }],
  });
  const before = frame(78821, 100, 0), hit = frame(78822, 81, 1), after = frame(78833, 81, 1);
  const next = frame(78835, 70, 2, 2);
  for (const f of [before, hit, after, next]) timeline.push(f);
  const sample = f => hudFeedback(timeline, f, f.players[0]);
  assert.deepEqual(sample(before), { damage: 0, kill: 0, cash: undefined });
  assert.deepEqual(sample(hit), { damage: 1, kill: 1, cash: undefined });
  assert.ok(sample(after).damage > .5 && sample(after).damage < 1);
  assert.deepEqual(sample(next), { damage: 0, kill: 0, cash: undefined });
  assert.deepEqual(sample(hit), { damage: 1, kill: 1, cash: undefined });
});

test('the cash readout and kill glow follow the selected player through seeks and round changes', () => {
  const timeline = new FrameTimeline();
  const frame = (tick, money, round = 1) => ({
    tick, tickRate: 64, matchTimeSec: tick / 64, score: { roundNumber: round },
    players: [{ id: 'a', alive: true, money, roundKills: Number(tick >= 2) }, { id: 'b', alive: true, money: 4500 }],
  });
  const frames = [frame(1, 3250), frame(2, 6800), frame(18, 6800), frame(34, 6800), frame(35, 5900), frame(36, 5300, 2)];
  for (const f of frames) timeline.push(f);
  const sample = (i, slot = 0) => hudFeedback(timeline, frames[i], frames[i].players[slot]);
  assert.equal(sample(0).cash, undefined);
  assert.deepEqual(sample(2).cash, { from: 3250, progress: .5 });
  assert.equal(sample(2).kill, 1);
  assert.equal(sample(2, 1).cash, undefined);
  assert.equal(sample(3).cash, undefined);
  assert.ok(sample(3).kill < .2);
  assert.deepEqual(sample(4).cash, { from: 6800, progress: 0 });
  assert.equal(sample(5).cash, undefined);
  assert.deepEqual(sample(1).cash, { from: 3250, progress: 0 });
});
