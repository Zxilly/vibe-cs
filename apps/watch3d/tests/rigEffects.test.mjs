import assert from 'node:assert/strict';
import test from 'node:test';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { sampleEffects } from '../src/renderer/viewmodel/rigEffects.ts';

function frame(tick, activeWeapon, weaponAction, props = {}) {
  return {
    tick: Math.floor(tick), tickRate: 64, matchTimeSec: tick / 64, serverTimeMs: tick * 1000 / 64,
    grenades: [], score: { roundNumber: 1 },
    players: [{ id: 'p', alive: true, activeWeapon, weaponAction, position: { x: 0, y: 0, z: 0 },
      pitch: 0, yaw: 0, ...props }],
  };
}

const shot = (startTick, variant = 100) => ({ kind: 'fire', startTick, variant });
const effects = (f, t) => sampleEffects(f, f.players[0], t);

test('subtick sampling, pause and rewind reproduce a burst without duplicate or future shots', () => {
  const t = new FrameTimeline();
  for (const tick of [64, 66, 70, 72, 76, 80]) {
    t.push(frame(tick, 'ak47', shot(tick < 70 ? 64 : tick < 76 ? 70 : 76)));
  }
  const sample = () => effects(t.atTick(71.5), t);
  const burst = sample();
  assert.deepEqual(burst.shots.map(s => s.seed), [64, 70]);
  assert.equal(burst.shots[1].age, 1.5 / 64);
  assert.ok(burst.flash > 0 && burst.flash < 1);
  assert.equal(effects(t.atTick(78), t).shots.length, 3);
  assert.deepEqual(sample(), burst);
  assert.deepEqual(effects(frame(144, 'ak47', shot(76))), effects(frame(144, 'ak47')));
  assert.deepEqual(effects(frame(64, 'ak47', shot(65))), effects(frame(64, 'ak47')));
});

test('a flash and spent casing survive an immediate reload or inspect', () => {
  const t = new FrameTimeline();
  t.push(frame(64, 'ak47', shot(64)));
  for (const kind of ['reload', 'inspect']) {
    const sample = tick => effects(frame(tick, 'ak47', { kind, startTick: 65 }), t);
    assert.equal(sample(65).flash, effects(frame(65, 'ak47', shot(64))).flash);
    assert.equal(sample(89).shots[0].age, 25 / 64);
    assert.equal(sample(89).flash, 0);
    assert.equal(sample(100).shots.length, 0);
  }
});

test('death, weapon changes, redeploy and round boundaries end a burst even if the next gun matches', () => {
  for (const boundary of [
    frame(68, 'ak47', shot(64), { alive: false }), frame(68, 'knife'),
    frame(68, 'ak47', { kind: 'draw', startTick: 68 }),
    { ...frame(68, 'ak47', shot(64)), score: { roundNumber: 0 } },
  ]) {
    const t = new FrameTimeline();
    t.push(frame(64, 'ak47', shot(64)));
    t.push(boundary);
    const now = frame(72, 'ak47', shot(70));
    t.push(now);
    assert.deepEqual(effects(now, t), effects(now));
  }
});

test('pistol effects respect the silencer and alternating left/right shots', () => {
  const gun = (name, extra) => effects(frame(65, name, shot(64), extra));
  assert.ok(gun('USP-S').flash < gun('USP-S', { silenced: false }).flash);
  assert.equal(gun('revolver').shots.length, 0);
  assert.equal(gun('taser').shots.length, 0);
  const t = new FrameTimeline();
  t.push(frame(2684, 'elite', shot(2684)));
  t.push(frame(2694, 'elite', shot(2694, 101)));
  const right = effects(t.last, t);
  assert.equal(right.leftFire, false);
  assert.deepEqual(right.shots.map(s => s.left), [true, false]);
  const fire = { kind: 'fire', startTick: 2710 };
  t.push(frame(2710, 'elite', fire, { ammo: 1 }));
  assert.equal(effects(t.last, t).leftFire, true);
  t.push(frame(2720, 'elite', { ...fire, startTick: 2720 }, { ammo: 0 }));
  assert.deepEqual(effects(t.last, t).shots.slice(-2).map(s => s.left), [true, false]);
});

test('bolt and pump actions delay ejection until the cycle, including after a reload', () => {
  for (const [key, delay] of [['awp', .35], ['nova', .24]]) {
    const t = new FrameTimeline();
    t.push(frame(64, key, shot(64)));
    assert.equal(effects(frame(67, key, shot(64))).shots.length, 0);
    const tick = 64 + Math.ceil(delay * 64);
    const round = effects(frame(tick, key, { kind: 'reload', startTick: 67 }), t);
    assert.deepEqual(round.shots, [{ age: (tick - 64) / 64 - delay, seed: 64, left: false }]);
  }
});

test('throwing hides the grenade after release and non-ballistic takes never emit gunfire', () => {
  assert.equal(effects(frame(120, 'flashbang', shot(64, 201))).hideItem, false);
  assert.equal(effects(frame(65, 'flashbang', shot(64, 202))).hideItem, false);
  assert.equal(effects(frame(72, 'flashbang', shot(64, 202))).hideItem, true);
  for (const name of ['knife', 'flashbang', 'c4', 'healthshot']) {
    const fx = effects(frame(65, name, shot(64)));
    assert.equal(fx.shots.length, 0);
    assert.equal(fx.flash, 0);
  }
});
