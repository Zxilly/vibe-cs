import assert from 'node:assert/strict';
import test from 'node:test';
import { DirectionalLight, HemisphereLight } from 'three/webgpu';
import { SmokeInteractions } from '../src/cstv/smokeInteractions.ts';
import { MapEffects } from '../src/renderer/MapEffects.ts';
import { Smoke } from '../src/renderer/Smoke.ts';

const centre = { x: 100, y: 200, z: 36 };
const shot = { start: { ...centre, x: -400 }, end: { ...centre, x: 600 }, tick: 100 };
function sample(events, tick, startTick = 0) {
  const cloud = { position: { ...centre, z: 0 }, radius: 100, opacity: 1, startTick };
  events.apply(cloud, tick, 100);
  return cloud;
}

test('HE only affects established clouds in range and fades residual smoke over seven seconds', () => {
  const events = new SmokeInteractions();
  events.detonate(100, centre);
  events.detonate(100, { ...centre, z: 410 });
  assert.equal(sample(events, 99).blasts, undefined);
  assert.equal(sample(events, 150, 60).blasts, undefined);
  assert.equal(sample(events, 100).blasts[0].flash, 250);
  const cloud = sample(events, 150);
  assert.equal(cloud.blasts.length, 1);
  const [blast] = cloud.blasts;
  assert.deepEqual(blast.offset, { x: 0, y: 0, z: 0 });
  assert.ok(blast.flash < 0.001);
  assert.equal(blast.recovery, 0);
  assert.equal(sample(events, 600).blasts[0].recovery, 1);
  assert.ok(sample(events, 600).blasts[0].surface > 0);
  assert.equal(sample(events, 800).blasts, undefined);
  events.clear();
  assert.equal(sample(events, 150).blasts, undefined);
  assert.equal(cloud.blasts.length, 1);
});

test('advected bullets cull misses and degenerate shots, outlive tracers and close after one second', () => {
  const events = new SmokeInteractions();
  events.shoot(shot);
  events.shoot({ ...shot, end: shot.start });
  events.shoot({ ...shot, start: { ...shot.start, y: -500 }, end: { ...shot.end, y: -500 } });
  assert.equal(sample(events, 102).bullets, undefined);
  const bullets = sample(events, 110).bullets;
  assert.equal(bullets.length, 1);
  assert.deepEqual(bullets[0], {
    offset: { x: -500, y: 1, z: 0 }, delta: { x: 1000, y: 0, z: 0 }, age: 0.1, invLengthSq: 1e-6,
  });
  assert.equal(sample(events, 175).bullets.length, 1);
  assert.equal(sample(events, 200).bullets, undefined);
});

test('pooled smoke uniforms reset after a seek and retain the newest 5 blasts and 16 shots', () => {
  const events = new SmokeInteractions();
  for (let i = 0; i < 20; i++) {
    events.detonate(100, { ...centre, y: centre.y - i });
    events.shoot(shot);
  }
  const s = new Smoke();
  const transform = { scale: 1, source2ToSandbox: (p, out) => out.copy(p) };
  const key = new DirectionalLight(), fill = new HemisphereLight();
  const sync = tick => s.sync(sample(events, tick), transform, { matchTimeSec: tick / 100, tickRate: 100 }, key, fill);
  sync(150);
  assert.equal(s.uBlasts.value, 5);
  assert.equal(s.origins[0].z, 15);
  assert.equal(s.uShots.value, 16);
  sync(50);
  assert.equal(s.uBlasts.value, 0);
  assert.equal(s.uShots.value, 0);
  sync(150);
  assert.equal(s.uShots.value, 16);
});

test('map shadow slots follow the active slice even as it shrinks, with HE but no bullet attenuation', () => {
  const effects = new MapEffects();
  const events = new SmokeInteractions();
  events.shoot(shot);
  const uncarved = sample(events, 150);
  events.detonate(100, centre);
  const carved = sample(events, 150);
  effects.pushFrame({ smokes: Array(10).fill(uncarved) });
  assert.equal(effects.uSmokeCount.value, 8);
  effects.pushFrame({ smokes: [carved, uncarved] });
  assert.equal(effects.uSmokeCount.value, 2);
  assert.deepEqual(effects.uSmokeCloud.array[0].toArray(), [100, 200, 36, 100]);
  assert.equal(effects.uSmokeMeta.array[0].x, 0.02);
  assert.equal(effects.uSmokeMeta.array[1].x, 1);
  effects.pushFrame({ smokes: [uncarved] });
  assert.equal(effects.uSmokeMeta.array[0].x, 1);
  effects.pushFrame(null);
  assert.equal(effects.uSmokeCount.value, 0);
});
