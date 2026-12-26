import assert from 'node:assert/strict';
import test from 'node:test';
import { PerspectiveCamera } from 'three';
import { cameraKick } from '../src/cstv/cameraKick.ts';
import { FrameTimeline } from '../src/cstv/FrameTimeline.ts';
import { aimThroughEyes } from '../src/renderer/playerPov.ts';

const aim = 'CCSPlayerPawn.CCSPlayer_AimPunchServices.';
const view = 'CCSPlayerPawn.CCSPlayer_CameraServices.';
const close = (actual, expected) => assert.ok(Math.abs(actual - expected) < .003, actual + ' != ' + expected);

test('spectator kick agrees with the desktop solver at fractional impulse ages', () => {
  // Same recorded sample as crates/demo/src/replay_snapshots/view/punch.rs.
  const burst = {
    [aim + 'm_predictableBaseTick']: 194,
    [aim + 'm_predictableBaseTickInterpAmount']: .354,
    [aim + 'm_predictableBaseAngle']: [-.09786, -.05058, 0],
    [aim + 'm_predictableBaseAngleVel']: [-33.33891, .03715, 0],
    [view + 'm_nCsViewPunchAngleTick']: 193,
    [view + 'm_flCsViewPunchAngleTickRatio']: .354,
    [view + 'm_vecCsViewPunchAngle']: [-1.35098, .25165, 0],
  };
  const [pitch, yaw, roll] = cameraKick(burst, 100, 64);
  close(pitch, -1.05425);
  close(yaw, .10438);
  close(roll, 0);
  assert.equal(cameraKick(burst, 400, 64), undefined);
  assert.equal(cameraKick(burst, 1, 64), undefined);
  assert.equal(cameraKick(burst, undefined, 64), undefined);
});

test('recorded recoil moves the observer camera without rotating the tactical aim', () => {
  const camera = new PerspectiveCamera();
  const player = {
    pitch: 9.6645355, yaw: -95.249405,
    cameraKick: cameraKick({
      [aim + 'm_predictableBaseTick']: 261258,
      [aim + 'm_predictableBaseTickInterpAmount']: .109118,
      [aim + 'm_predictableBaseAngle']: [-2.304628, -.096491, 0],
      [aim + 'm_predictableBaseAngleVel']: [-60.76184, 6.060968, 0],
      [view + 'm_nCsViewPunchAngleTick']: 261256,
      [view + 'm_flCsViewPunchAngleTickRatio']: .609118,
      [view + 'm_vecCsViewPunchAngle']: [-1.808624, .398941, 0],
    }, 130628, 64),
  };
  aimThroughEyes(camera, { scale: .01, source2ToSandbox() {} }, player);
  close(-camera.rotation.x * 180 / Math.PI, 5.78175);
  close(camera.rotation.y * 180 / Math.PI + 90, -94.9373);
  close(player.pitch, 9.6645355);
  close(player.yaw, -95.249405);
});

test('damage has its own clock and stale network state cannot restart the effect', () => {
  const damage = {
    [aim + 'm_unpredictableBaseTick']: 201,
    [aim + 'm_unpredictableBaseAngle']: [-.3206744, 0, 0],
  };
  close(cameraKick(damage, 100, 64)[0], -.3206744 * .9);
  assert.equal(cameraKick(damage, 102, 64), undefined);
  assert.equal(cameraKick({ ...damage, [aim + 'm_unpredictableBaseTick']: 0 }, 1, 64), undefined);
});

test('interpolation smooths recovery without showing a new kick before its shot', () => {
  const timeline = new FrameTimeline();
  for (const [tick, startTick, pitch] of [[10, 10, -4], [11, 10, -3], [12, 12, -5]]) {
    timeline.push({ tick, tickRate: 64, matchTimeSec: tick / 64, serverTimeMs: tick / .064,
      score: { roundNumber: 2 }, grenades: [], players: [{ id: '1', alive: true,
        pitch: 0, yaw: 0, health: 90, position: { x: 0, y: 0, z: 0 },
        cameraKick: [pitch, 0, 0], weaponAction: { kind: 'fire', startTick } }] });
  }
  close(timeline.atTick(10.5).players[0].cameraKick[0], -3.5);
  close(timeline.atTick(11.9).players[0].cameraKick[0], -3);
  close(timeline.atTick(12).players[0].cameraKick[0], -5);
});
