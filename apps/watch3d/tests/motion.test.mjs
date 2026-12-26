import assert from 'node:assert/strict';
import test from 'node:test';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { sampleMotion } from '../src/renderer/viewmodel/motion.ts';

function frame(tick, activeWeapon, weaponAction, props = {}) {
  return {
    tick: Math.floor(tick), tickRate: 64, matchTimeSec: tick / 64, serverTimeMs: tick * 1000 / 64,
    grenades: [], score: { roundNumber: 1 },
    players: [{ id: 'p', alive: true, activeWeapon, weaponAction, position: { x: 0, y: 0, z: 0 },
      pitch: 0, yaw: 0, ...props }],
  };
}

const shot = (startTick, variant = 100) => ({ kind: 'fire', startTick, variant });
const pose = (f, t) => sampleMotion(f, f.players[0], t);

test('subtick sampling, pause and rewind reproduce the same burst without duplicate or future shots', () => {
  const t = new FrameTimeline();
  for (const tick of [64, 66, 70, 72, 76, 80]) {
    t.push(frame(tick, 'ak47', shot(tick < 70 ? 64 : tick < 76 ? 70 : 76)));
  }
  const sample = () => pose(t.atTick(71.5), t);
  const burst = sample();
  assert.deepEqual(burst.shots.map(s => s.seed), [64, 70]);
  assert.equal(burst.shots[1].age, 1.5 / 64);
  assert.notEqual(burst.rotation.x, pose(frame(71.5, 'ak47', shot(70))).rotation.x);
  assert.ok(burst.flash > 0 && burst.flash < 1);
  assert.equal(pose(t.atTick(78), t).shots.length, 3);
  assert.deepEqual(sample(), burst);
  assert.deepEqual(pose(frame(144, 'ak47', shot(76))), pose(frame(144, 'ak47')));
});

test('spent casings finish their flight across an immediate reload or inspect', () => {
  const t = new FrameTimeline();
  t.push(frame(1976, 'usp_silencer', shot(1976)));
  for (const kind of ['reload', 'inspect']) {
    const f = frame(2001, 'usp_silencer', { kind, startTick: 2001 });
    const motion = pose(f, t);
    assert.equal(motion.shots[0].age, 25 / 64);
    assert.deepEqual(motion.rotation, pose(f).rotation);
    assert.equal(motion.flash, 0);
    assert.equal(pose(frame(2012, 'usp_silencer', f.players[0].weaponAction), t).shots.length, 0);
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
    assert.deepEqual(pose(now, t), pose(now));
  }
});

test('silencers, empty slides, hand alternation and revolvers have distinct firing mechanics', () => {
  const gun = (name, extra) => pose(frame(65, name, shot(64), extra));
  assert.ok(gun('USP-S').flash < gun('USP-S', { silenced: false }).flash);
  assert.ok(gun('Deagle').rotation.x > gun('M4A4').rotation.x);
  assert.equal(gun('revolver').shots.length, 0);
  assert.equal(gun('taser').bolt, 0);
  assert.ok(pose(frame(108, 'glock', shot(64), { ammo: 0 })).bolt > 0.03);
  assert.equal(pose(frame(108, 'glock', shot(64), { ammo: 2 })).bolt, 0);
  const t = new FrameTimeline();
  t.push(frame(2684, 'elite', shot(2684)));
  t.push(frame(2694, 'elite', shot(2694, 101)));
  const right = pose(t.last, t);
  assert.equal(right.leftFire, false);
  assert.deepEqual(right.shots.map(s => s.left), [true, false]);
  const fire = { kind: 'fire', startTick: 2710 };
  t.push(frame(2710, 'elite', fire, { ammo: 1 }));
  assert.equal(pose(t.last, t).leftFire, true);
  t.push(frame(2720, 'elite', { ...fire, startTick: 2720 }, { ammo: 0 }));
  assert.deepEqual(pose(t.last, t).shots.slice(-2).map(s => s.left), [true, false]);
});

test('manual bolts and pump actions delay ejection and move the appropriate hand', () => {
  assert.equal(pose(frame(67, 'awp', shot(64))).shots.length, 0);
  const bolt = pose(frame(90, 'awp', shot(64)));
  assert.ok(bolt.bolt > 0.09 && bolt.rightBolt === 1);
  assert.equal(bolt.shots.length, 1);
  const pump = pose(frame(82, 'nova', shot(64)));
  assert.ok(pump.bolt > 0.07 && pump.support.z === pump.bolt);
  assert.equal(pump.shots.length, 1);
});

test('P90 unhooks the top magazine before pulling it clear of the sights', () => {
  const reload = { kind: 'reload', startTick: 64, endTick: 264 };
  const latch = pose(frame(100, 'p90', reload));
  assert.ok(latch.magazineTilt < 0 && latch.magazine.z > .05);
  const away = pose(frame(120, 'p90', reload));
  assert.ok(away.magazine.x < -.25 && away.magazine.y > .08);
  assert.deepEqual(away.support, away.magazine);
  const seated = pose(frame(154, 'p90', { ...reload, insertTick: 154 }));
  assert.deepEqual(seated.magazine, { x: 0, y: 0, z: 0 });
});

test('reload moves the support hand with the magazine, seats it, charges, then returns to rest', () => {
  const reload = { kind: 'reload', startTick: 64, endTick: 222 };
  const out = pose(frame(109, 'ak47', reload));
  assert.equal(out.grip, 1);
  assert.deepEqual(out.support, out.magazine);
  assert.ok(out.magazine.y < -0.3 && out.magazineTilt > 0.3);
  assert.equal(pose(frame(109, 'nova', reload)).magazine.y, 0);
  const seated = { ...reload, variant: 801, insertTick: 135 };
  const pull = pose(frame(187, 'ak47', seated));
  assert.equal(pull.magazine.y, 0);
  assert.ok(pull.bolt > 0.06 && pull.charge === 1 && pull.grip === 0);
  assert.deepEqual(pose(frame(222, 'ak47', seated)), pose(frame(222, 'ak47')));
  assert.equal(pose(frame(135, 'USP-S', seated, { ammo: 0 })).bolt, 0);
  const interrupted = { ...reload, cancelTick: 100 };
  assert.deepEqual(pose(frame(111, 'ak47', interrupted)), pose(frame(111, 'ak47')));
});

test('draw and inspect use demo endpoints and knife identification, including the inspect exit', () => {
  const draw = { kind: 'draw', startTick: 64, endTick: 128 };
  assert.ok(pose(frame(70, 'M4A4', draw)).position.y < -0.2);
  assert.equal(pose(frame(128, 'M4A4', draw)).action, 'idle');
  const knife = pose(frame(96, 'knife', draw, { weaponDefIndex: 515 }));
  assert.ok(knife.butterfly > 0 && knife.butterfly < 1);
  const inspect = { kind: 'inspect', startTick: 64 };
  const close = { ...inspect, variant: 1001, cancelTick: 168 };
  assert.ok(pose(frame(168, 'ak47', inspect)).rotation.y > 0.9);
  assert.ok(pose(frame(184, 'ak47', close)).rotation.y > 0.5);
  assert.deepEqual(pose(frame(225, 'ak47', close)), pose(frame(225, 'ak47')));
});

test('a one-tick draw into inspect and a slash retain the outgoing pose across seeks', () => {
  const t = new FrameTimeline();
  const draw = { kind: 'draw', startTick: 100, endTick: 164 };
  const inspect = { kind: 'inspect', startTick: 101 };
  for (let i = 100; i < 130; i++) {
    t.push(frame(i, 'knife_butterfly', i === 100 ? draw : i < 108 ? inspect : shot(108, 501)));
  }
  const at = tick => pose(t.atTick(tick), t);
  const start = at(101);
  assert.equal(start.action, 'inspect');
  assert.ok(start.position.y < -.25);
  const slash = at(108);
  assert.equal(slash.action, 'fire');
  assert.ok(Math.abs(at(107.99).position.y - slash.position.y) < .001);
  assert.ok(Math.abs(at(107.99).rotation.z - slash.rotation.z) < .001);
  const middle = at(111.5);
  assert.notDeepEqual(at(124).position, middle.position);
  assert.deepEqual(at(111.5), middle);
  assert.deepEqual(at(101), start);
});

test('a cancelled knife inspect settles the handle without a second flip', () => {
  const inspect = { kind: 'inspect', startTick: 20, cancelTick: 67, variant: 1001 };
  const at = tick => pose(frame(tick, 'knife_butterfly', inspect)).butterfly;
  const away = p => Math.abs(p - Math.round(p));
  assert.ok(away(at(67)) > .2);
  assert.ok(away(at(80)) < away(at(67)));
  assert.ok(away(at(95)) < away(at(80)));
  assert.equal(away(at(121)), 0);
});

test('a cut never carries the old pose through a respawn, weapon change or missing packets', () => {
  const inspect = { kind: 'inspect', startTick: 50 };
  for (const boundary of [
    frame(149, 'knife', inspect, { alive: false }), frame(149, 'ak47'),
    { ...frame(149, 'knife', inspect), score: { roundNumber: 2 } }, undefined,
  ]) {
    const t = new FrameTimeline();
    t.push(frame(125, 'knife', inspect));
    if (boundary) t.push(boundary);
    const draw = frame(150, 'knife', { kind: 'draw', startTick: 150 });
    t.push(draw);
    assert.deepEqual(pose(draw, t), pose(draw));
  }
});

test('AK charging contact follows the draw and magazine insertion anchors the tap', () => {
  const action = { kind: 'draw', startTick: 50, endTick: 150 };
  const charge = pose(frame(95, 'ak47', action));
  assert.ok(charge.bolt > .06);
  assert.equal(charge.charge, 1);
  assert.deepEqual(charge.support, { x: 0, y: 0, z: 0 });
  assert.equal(pose(frame(130, 'ak47', action)).charge, 0);
  const reload = { kind: 'reload', startTick: 50, endTick: 250, insertTick: 124 };
  const seat = pose(frame(124, 'ak47', reload));
  assert.deepEqual(seat.magazine, { x: 0, y: 0, z: 0 });
  assert.equal(seat.magazineTilt, 0);
  assert.equal(seat.grip, 1);
  assert.equal(pose(frame(160, 'ak47', reload)).grip, 0);
  assert.ok(pose(frame(112, 'ak47', reload)).magazine.y < -.1);
});

test('AK stock and carrier travel before the muzzle peaks and settles', () => {
  const sample = ticks => pose(frame(64 + ticks, 'ak47', shot(64)));
  const flash = sample(1.4), peak = sample(4), settled = sample(10);
  assert.ok(flash.bolt > .045 && flash.flash > .6);
  assert.ok(flash.position.z > peak.position.z);
  assert.ok(flash.rotation.x > 0 && flash.rotation.x < .025);
  assert.ok(peak.rotation.x > .055 && peak.flash < .01);
  assert.equal(settled.rotation.x, 0);
  assert.deepEqual(sample(1.4), flash);
});

test('a shot continues its flash and recoil through an immediate reload', () => {
  const t = new FrameTimeline();
  t.push(frame(64, 'ak47', shot(64)));
  const reload = frame(65, 'ak47', { kind: 'reload', startTick: 65 });
  t.push(reload);
  const m = pose(reload, t);
  assert.equal(m.action, 'reload');
  const uninterrupted = pose(frame(65, 'ak47', shot(64)));
  assert.equal(m.rotation.x, uninterrupted.rotation.x);
  assert.ok(m.flash > 0 && m.rotation.x > 0 && m.bolt > .045);
  assert.deepEqual(m.shots.map(s => s.seed), [64]);
  assert.equal(pose(frame(74, 'ak47', reload.players[0].weaponAction), t).flash, 0);
});

test('pin pulls, throws, knife swings and stabs use separate non-ballistic paths', () => {
  assert.equal(pose(frame(120, 'flashbang', shot(64, 201))).hideItem, false);
  const thrown = pose(frame(74, 'flashbang', shot(64, 202)));
  assert.equal(thrown.hideItem, true);
  assert.equal(thrown.release, 1);
  assert.equal(thrown.shots.length, 0);
  const slash = pose(frame(74, 'knife', shot(64, 500)));
  const back = pose(frame(74, 'knife', shot(64, 501)));
  const stab = pose(frame(84, 'knife', shot(64, 502)));
  assert.ok(slash.rotation.y * back.rotation.y < 0);
  assert.ok(stab.position.z < slash.position.z);
  assert.equal(stab.flash, 0);
});

test('sway tracks movement, wraps view angles and ignores teleports', () => {
  const t = new FrameTimeline();
  t.push(frame(64, 'ak47', undefined, { yaw: 179 }));
  const aim = x => frame(71, 'ak47', undefined, { yaw: -179, position: { x, y: 0, z: 0 } });
  const still = pose(aim(0), t);
  assert.ok(Math.abs(still.rotation.y) < 0.003);
  assert.notDeepEqual(pose(aim(24), t), still);
  assert.deepEqual(pose(aim(2400), t), pose(aim(2400)));
});
