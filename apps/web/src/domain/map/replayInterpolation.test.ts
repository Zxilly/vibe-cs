import { describe, expect, it } from 'vitest';

import type { ReplayFrameRecord } from '../../shared/desktop/dto';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import {
  interpolateDynamicPropState,
  interpolateReplayFrame,
  projectileTrails,
  replayPlayerPov,
} from './replayModel';
import { REPLAY_FRAMES, replayMotion } from '../../test/fixtures/matchAnalysis';

describe('interpolateDynamicPropState', () => {
  it('steps visibility at the recorded tick and supports reverse seeks', () => {
    const prop: ReplayDynamicProp = {
      id: 101, kind: 'breakable', name: null, spawn_origin: [-1919, -269.84375, -72], spawn_angles: [0, -11.5, 0],
      states: [
        { tick: 1710, intact: false, angles: [0, -11.5, 0], interpolate: false },
        { tick: 4361, intact: true, angles: [0, -11.5, 0], interpolate: false },
      ],
    };
    expect([1710, 4360.9, 4361, 1709.9].map((tick) => interpolateDynamicPropState(prop, tick).intact))
      .toEqual([false, false, true, true]);
    expect(interpolateDynamicPropState(prop, 1709).angles).toEqual(prop.spawn_angles);
  });

  it('interpolates the short arc only for continuous door moves', () => {
    const prop: ReplayDynamicProp = {
      id: 415, kind: 'rotating_door', name: 'control_door', spawn_origin: [100, 200, -100], spawn_angles: [2, 179, -4],
      states: [
        { tick: 8, intact: true, angles: [2, 179, -4], interpolate: false },
        { tick: 12, intact: true, angles: [4, -179, 2], interpolate: true },
        { tick: 24, intact: true, angles: [2, 179, -4], interpolate: false },
      ],
    };
    expect([24, 23.5, 12, 10, 7].map((tick) => interpolateDynamicPropState(prop, tick).angles))
      .toEqual([[2, 179, -4], [4, -179, 2], [4, -179, 2], [3, 180, -1], [2, 179, -4]]);
  });
});

describe('replay presentation interpolation', () => {
  const player = { ...REPLAY_FRAMES[0]!.players[0]!, id: 'focus', position: [0, 0, 0] as [number, number, number], yaw: 179, pitch: 10, health: 100 };
  const projectile = { id: 'projectile:1:2', owner_id: 'focus', kind: 'smoke', phase: 'flying' as const, start_tick: 0, end_tick: 15, position: [0, 0, 32] as [number, number, number], active: true, radius: null, masks_vision: false, flames: [] };
  const frames: ReplayFrameRecord[] = [
    { tick: 0, players: [player], projectiles: [projectile], bomb: null },
    { tick: 16, players: [{ ...player, position: [16, 32, 48], yaw: -179, pitch: 30, health: 40 }], projectiles: [{ ...projectile, position: [16, 0, 48], active: false }], bomb: null },
  ];

  it('lerps position and shortest-path angles while keeping discrete state at its source tick', () => {
    const frame = interpolateReplayFrame(frames, 8, 64)!;
    expect(frame.players[0]).toMatchObject({ position: [8, 16, 24], yaw: 180, pitch: 20, health: 100 });
    expect(frame.projectiles[0]?.position).toEqual([8, 0, 40]);
    expect(interpolateReplayFrame(frames, 16, 64)?.players[0]?.health).toBe(40);
    expect(frames[0]?.players[0]?.position).toEqual([0, 0, 0]);
  });

  it('decays flash at fractional ticks and lerps punch while holding discrete weapon state', () => {
    const samples = structuredClone(frames);
    const left = samples[0]!.players[0]!;
    const right = samples[1]!.players[0]!;
    left.motion = replayMotion({ active_weapon_entity: 1, active_weapon_ammo: 5, aim_punch_pitch: -1,
      aim_punch_yaw: 1, flash_remaining: 2, flash_max_alpha: 200, flash_onset_tick: 0 });
    right.motion = replayMotion({ active_weapon_entity: 1, active_weapon_ammo: 4, aim_punch_pitch: -5,
      aim_punch_yaw: 3, scoped: true, zoom_level: 1, fov_override: 40,
      flash_remaining: 1.75, flash_max_alpha: 200, flash_onset_tick: 0 });
    const at = (tick: number) => replayPlayerPov(interpolateReplayFrame(samples, tick, 64)!.players[0]!);
    expect(at(6.5)).toMatchObject({
      aimPunchPitch: -2.625, aimPunchYaw: 1.8125, flashRemaining: 2 - 6.5 / 64, flashMaxAlpha: 200,
      activeWeaponEntity: 1, activeWeaponAmmo: 5, scoped: false, zoomLevel: 0, fovOverride: null,
    });
    expect(at(16)).toMatchObject({ activeWeaponAmmo: 4, scoped: true, zoomLevel: 1, fovOverride: 40 });
    right.motion.active_weapon_entity = 0x4001;
    expect(at(8)).toMatchObject({ activeWeaponEntity: 1, aimPunchPitch: -1 });
    right.motion.active_weapon_entity = 1;
    right.alive = false;
    expect(at(8)).toMatchObject({ aimPunchPitch: -1, flashRemaining: 1.875 });
  });

  it('applies a new flash at its recorded onset and blocks interpolation across pawn incarnations', () => {
    const samples = structuredClone(frames);
    samples[0]!.players[0]!.motion = replayMotion({ pawn_entity: 1 });
    const right = samples[1]!.players[0]!;
    right.motion = replayMotion({ pawn_entity: 1, flash_onset_tick: 10, flash_remaining: 3 - 6 / 64, flash_max_alpha: 255 });
    const at = (tick: number) => replayPlayerPov(interpolateReplayFrame(samples, tick, 64)!.players[0]!);
    expect(at(9.75).flashRemaining).toBe(0);
    expect(at(10).flashRemaining).toBe(3);
    expect(at(10.5).flashRemaining).toBe(3 - 0.5 / 64);
    expect(at(16.5).flashRemaining).toBe(3 - 6.5 / 64);
    right.motion.pawn_entity = 0x4001;
    expect(at(10.5).flashRemaining).toBe(0);
  });

  it('does not smear respawns, teleports or large source gaps', () => {
    const changed = structuredClone(frames);
    changed[1]!.players[0]!.alive = false;
    expect(interpolateReplayFrame(changed, 8, 64)?.players[0]?.position).toEqual([0, 0, 0]);
    changed[1]!.players[0]!.alive = true;
    changed[1]!.players[0]!.position = [2000, 0, 0];
    expect(interpolateReplayFrame(changed, 8, 64)?.players[0]?.position).toEqual([0, 0, 0]);
    changed[1]!.tick = 128;
    expect(interpolateReplayFrame(changed, 8, 64)?.players).toBe(changed[0]?.players);
    expect(interpolateReplayFrame(changed, 32, 64)?.projectiles).toEqual([]);
    expect(interpolateReplayFrame(frames, 16, 64)?.projectiles).toEqual([]);
  });

  it('lerps the crouch amount but keeps the look and inferno flames of the earlier sample', () => {
    const inferno = { ...projectile, id: 'effect:inferno:id:9:0', kind: 'inferno', phase: 'effect' as const, end_tick: 400, flames: [[1, 2, 3]] as [number, number, number][] };
    const crouching: ReplayFrameRecord[] = [
      { tick: 0, players: [{ ...player, duck: 0, weapon_item: 7, weapon_paint: { kit: 724, seed: 3, wear: 0.1 } }], projectiles: [inferno], bomb: null },
      { tick: 16, players: [{ ...player, duck: 1, weapon_item: 9, weapon_paint: null }], projectiles: [{ ...inferno, flames: [[1, 2, 3], [4, 5, 6]] }], bomb: null },
    ];
    const frame = interpolateReplayFrame(crouching, 4, 64)!;
    expect(frame.players[0]).toMatchObject({ duck: 0.25, weapon_item: 7, weapon_paint: { kit: 724, seed: 3, wear: 0.1 } });
    expect(frame.projectiles[0]?.flames).toEqual([[1, 2, 3]]);
    expect(interpolateReplayFrame(crouching, 16, 64)?.players[0]?.duck).toBe(1);
    const dead = structuredClone(crouching); dead[1]!.players[0]!.alive = false;
    expect(interpolateReplayFrame(dead, 8, 64)?.players[0]?.duck).toBe(0);
  });

  const he = { ...projectile, kind: 'he', id: 'projectile:278:721', end_tick: 12171, position: [253.65625, -367.28125, -137.6875] as [number, number, number] };
  const blast = { ...he, id: 'effect:he:id:278:12172', phase: 'effect' as const, start_tick: 12172, end_tick: 12194,
    position: [340.00567626953125, -351.5397644042969, -164.43661499023438] as [number, number, number] };
  const heFrames = (effect = blast): ReplayFrameRecord[] => [
    { tick: 12165, players: [], projectiles: [he], bomb: null },
    { tick: 12172, players: [], projectiles: [effect], bomb: null },
  ];

  it('moves an HE flight toward the recorded detonation while switching phase exactly at impact', () => {
    const replay = heFrames();
    expect(interpolateReplayFrame(replay, 12165, 64)?.projectiles).toEqual([he]);
    const midpoint = interpolateReplayFrame(replay, 12168.5, 64)?.projectiles[0];
    expect(midpoint?.id).toBe(he.id);
    expect(midpoint?.phase).toBe('flying');
    expect(midpoint?.position).toEqual(he.position.map((value, index) => (value + blast.position[index]!) / 2));
    expect(interpolateReplayFrame(replay, 12172, 64)?.projectiles).toEqual([blast]);
    expect(interpolateReplayFrame(replay, 12195, 64)?.projectiles).toEqual([]);
    expect(interpolateReplayFrame(replay, 12168.5, 64)?.projectiles[0]).toEqual(midpoint);
  });

  it('requires a matching HE detonation and keeps other observed projectile positions intact', () => {
    for (const effect of [
      { ...blast, id: 'effect:he:id:279:12172' },
      { ...blast, kind: 'flash' },
      { ...blast, owner_id: 'other' },
      { ...blast, start_tick: 12171 },
      { ...blast, active: false },
    ]) {
      expect(interpolateReplayFrame(heFrames(effect), 12168.5, 64)?.projectiles).toEqual([he]);
    }
    const reused = heFrames();
    reused[1]!.projectiles = [{ ...he, id: 'projectile:278:722', start_tick: 12172, end_tick: 12200 }];
    expect(interpolateReplayFrame(reused, 12168.5, 64)?.projectiles).toEqual([he]);
    const loneFlight = heFrames().slice(0, 1);
    expect(interpolateReplayFrame(loneFlight, 12168.5, 64)?.projectiles).toEqual([he]);
    expect(interpolateReplayFrame(loneFlight, 12172, 64)?.projectiles).toEqual([]);
  });

  const flash = { ...projectile, kind: 'flash', id: 'projectile:104:878', end_tick: 13261,
    position: [331.90625, -1594.5, -108.125] as [number, number, number] };
  const burst = { ...flash, id: 'effect:flash:id:104:13269', phase: 'effect' as const, start_tick: 13269, end_tick: 13298,
    position: [431.8977355957031, -1599.2449951171875, -139.1883544921875] as [number, number, number] };
  const flashFrames = (effect = burst): ReplayFrameRecord[] => [
    { tick: 13261, players: [], projectiles: [flash], bomb: null },
    { tick: effect.start_tick, players: [], projectiles: [effect], bomb: null },
  ];

  it('bridges a flash flight to its exact burst in a clipped retained window', () => {
    const replay = flashFrames();
    expect(interpolateReplayFrame(replay, 13261, 64)?.projectiles).toEqual([flash]);
    const midpoint = interpolateReplayFrame(replay, 13265, 64)?.projectiles[0];
    expect(midpoint).toEqual({ ...flash, position: flash.position.map((value, index) => (value + burst.position[index]!) / 2) });
    expect(interpolateReplayFrame(replay, 13268.875, 64)?.projectiles[0]?.id).toBe(flash.id);
    expect(interpolateReplayFrame(replay, 13269, 64)?.projectiles).toEqual([burst]);
    expect(interpolateReplayFrame(replay, 13299, 64)?.projectiles).toEqual([]);
    expect(interpolateReplayFrame(replay, 13265, 64)?.projectiles[0]).toEqual(midpoint);
    expect(replay[0]?.projectiles).toEqual([flash]);
  });

  it('keeps flash expiry when the exact nearby burst is absent', () => {
    for (const effect of [
      { ...burst, owner_id: 'other' },
      { ...burst, kind: 'he' },
      { ...burst, id: 'effect:flash:id:105:13269' },
      { ...burst, id: 'effect:flash:id:104:13270', start_tick: 13270 },
      { ...burst, active: false },
    ]) {
      expect(interpolateReplayFrame(flashFrames(effect), 13265, 64)?.projectiles).toEqual([]);
    }
    const replay = flashFrames();
    expect(interpolateReplayFrame(replay.slice(0, 1), 13265, 64)?.projectiles).toEqual([]);
    expect(interpolateReplayFrame(replay.slice(1), 13265, 64)).toBeNull();
    replay.splice(1, 0, { tick: 13264, players: [], projectiles: [], bomb: null });
    expect(interpolateReplayFrame(replay, 13263, 64)?.projectiles).toEqual([]);
  });

  it('builds projectile trails from their own identities rather than their owners', () => {
    const trails = projectileTrails(frames, 16, 64);
    expect(trails).toEqual([{ id: 'projectile:1:2', kind: 'smoke', points: [{ x: 0, y: 0, z: 32 }, { x: 16, y: 0, z: 48 }] }]);
  });
});
