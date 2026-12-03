/*
 * `unit` project — the arithmetic of 回放与热力图.
 *
 * No React and no DOM: everything asserted here is a function of the wire
 * records, which is the whole reason `replayModel.ts` is separate from the
 * view.
 */

import { describe, expect, it } from 'vitest';

import type { ReplayFrameRecord, ReplayPayload } from '../../shared/desktop/dto';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import {
  FOLLOW_HALF_SPAN,
  LEVEL_HEIGHT,
  PATH_SAMPLE_LIMIT,
  bombPhase,
  heightLevel,
  playerFocusBounds,
  buildEngagements,
  buildPlayerTracks,
  clampTick,
  currentEventId,
  frameAtTick,
  frameIndexAtTick,
  interpolateDynamicPropState,
  interpolateReplayFrame,
  projectileTrails,
  heatFloors,
  heatSamplesOf,
  normaliseSide,
  pathStride,
  playerMarkers,
  replayEventRows,
  replayEventsBetween,
  replayPlayerPov,
  roundBounds,
  roundEvents,
  sliceReplay,
} from './replayModel';
import {
  ANALYSIS,
  HEAT_POINTS,
  REPLAY,
  REPLAY_FRAMES,
  ROUND_21,
  TICK_RATE,
  replayMotion,
} from '../../test/fixtures/matchAnalysis';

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

describe('roundBounds', () => {
  it('reads the selected round out of the analysis', () => {
    expect(roundBounds(ANALYSIS, 21)).toEqual({
      startTick: ROUND_21.startTick,
      endTick: ROUND_21.endTick,
    });
  });

  it('is null for 「整场」 and for a round the analysis does not have', () => {
    expect(roundBounds(ANALYSIS, null)).toBeNull();
    // A hand-edited `?round=99` is a navigation, not an error: the workspace
    // shows the whole match rather than an empty canvas.
    expect(roundBounds(ANALYSIS, 99)).toBeNull();
    expect(roundBounds(undefined, 21)).toBeNull();
  });
});

describe('sliceReplay', () => {
  it('takes the whole stream when no round is selected', () => {
    const slice = sliceReplay(REPLAY, null);
    expect(slice?.startTick).toBe(149_000);
    expect(slice?.endTick).toBe(149_512);
    expect(slice?.frames).toHaveLength(REPLAY_FRAMES.length);
    expect(slice?.tickRate).toBe(TICK_RATE);
  });

  it('intersects the round with what the stream actually covers', () => {
    /* The round runs 148 920–150 440 and the stream only 149 000–149 512, so
       the slice is the overlap. Trusting the round alone would ask the view for
       frames that were never decoded. */
    const slice = sliceReplay(REPLAY, { startTick: ROUND_21.startTick, endTick: ROUND_21.endTick });
    expect(slice?.startTick).toBe(149_000);
    expect(slice?.endTick).toBe(149_512);
  });

  it('keeps impact and detonation history when frames are scoped to one round', () => {
    const heDetonations: ReplayPayload['he_detonations'] = [{ tick: 148_980, entity_id: 148, position: [1, 2, 3] }];
    const bulletTraces: ReplayPayload['bullet_traces'] = [{ tick: 148_980, start: [1, 2, 3], end: [10, 20, 30] }];
    const slice = sliceReplay({ ...REPLAY, he_detonations: heDetonations, bullet_traces: bulletTraces }, ROUND_21);
    expect(slice?.bulletTraces).toBe(bulletTraces);
    expect(slice?.startTick).toBeGreaterThan(heDetonations[0]!.tick);
    expect(slice?.heDetonations).toBe(heDetonations);
  });

  it('keeps the prop state before a selected replay range and the reset inside it', () => {
    const prop: ReplayDynamicProp = {
      id: 101, kind: 'breakable', name: null, spawn_origin: [10, 20, 30], spawn_angles: [0, 0, 0],
      states: [
        { tick: 149_008, intact: false, angles: [0, 0, 0], interpolate: false },
        { tick: 149_200, intact: true, angles: [0, 0, 0], interpolate: false },
      ],
    };
    const slice = sliceReplay({ ...REPLAY, fidelity: { ...REPLAY.fidelity, dynamic_props: [prop] } },
      { startTick: 149_016, endTick: 149_256 })!;
    const [viewProp] = slice.dynamicProps;
    expect(viewProp).toBe(prop);
    expect(interpolateDynamicPropState(viewProp!, slice.startTick).intact).toBe(false);
    expect(interpolateDynamicPropState(viewProp!, 149_200).intact).toBe(true);
  });

  it('is null when the round does not overlap the stream at all', () => {
    expect(sliceReplay(REPLAY, { startTick: 10, endTick: 900 })).toBeNull();
  });

  it('indexes exact combat ticks by affected player within the selected range', () => {
    const tick = 149_040;
    const hurt = { tick, victim_player_id: 'kael', attacker_player_id: 'sable', hitgroup: 1, damage: 100, armor_damage: 3, headshot: true };
    const death: ReplayPayload['death_events'][number] = { tick, victim_player_id: 'kael', attacker_player_id: 'sable',
      hitgroup: 1, weapon_item: 7, headshot: true, penetrated: 0, noscope: false, throughsmoke: false,
      ragdoll: {
        victim_position: [13.03125, -5, 64], attacker_position: [3, -5, 64],
        ragdoll_origin: null, ragdoll_velocity: [40, 0, -12], ragdoll_force: [1, 0, 0],
        force_is_direction: true, impact_position: null, force_bone: null,
        death_yaw: null, death_pose: null, death_frame: null,
      },
    };
    const thrown = { tick, player_id: 'sable', kind: 'flash' as const, strength: 1 };
    const slice = sliceReplay({ ...REPLAY, hurt_events: [{ ...hurt, tick: tick - 1 }, hurt], death_events: [death],
      grenade_throw_events: [thrown] }, { startTick: tick, endTick: tick + 30 })!;
    expect(replayEventsBetween(slice.hurtEvents, tick, tick)).toEqual([hurt]);
    expect(slice.hurtEventsByPlayer.get('kael')).toEqual([hurt]);
    expect(slice.hurtEventsByPlayer.get('sable')).toEqual([hurt]);
    expect(slice.deathEventsByPlayer.get('kael')).toEqual([death]);
    expect(slice.deathEventsByPlayer.get('kael')?.[0]?.ragdoll).toBe(death.ragdoll);
    expect(slice.grenadeThrowEventsByPlayer.get('sable')).toEqual([thrown]);
  });

  it('is null for a payload with no usable range', () => {
    const broken: ReplayPayload = {
      ...REPLAY,
      frames: [],
      fidelity: { ...REPLAY.fidelity, start_tick: 0, end_tick: 0 },
    };
    expect(sliceReplay(broken, null)).toBeNull();
    expect(sliceReplay(undefined, null)).toBeNull();
  });
});

describe('clampTick', () => {
  const range = { startTick: 100, endTick: 200 };

  it('keeps the playhead inside the slice without losing fractional elapsed ticks', () => {
    expect(clampTick(150.7, range)).toBe(150.7);
    expect(clampTick(-4, range)).toBe(100);
    expect(clampTick(9_999, range)).toBe(200);
  });

  it('falls back to the start rather than propagating NaN', () => {
    expect(clampTick(Number.NaN, range)).toBe(100);
  });
});

describe('frameIndexAtTick', () => {
  it('finds the last frame at or before the playhead', () => {
    expect(frameIndexAtTick(REPLAY_FRAMES, 149_000)).toBe(0);
    expect(frameIndexAtTick(REPLAY_FRAMES, 149_100)).toBe(1);
    expect(frameIndexAtTick(REPLAY_FRAMES, 149_512)).toBe(REPLAY_FRAMES.length - 1);
  });

  it('is -1 before the first frame, and frameAtTick is null there', () => {
    expect(frameIndexAtTick(REPLAY_FRAMES, 1)).toBe(-1);
    expect(frameAtTick(REPLAY_FRAMES, 1)).toBeNull();
    expect(frameIndexAtTick([], 149_000)).toBe(-1);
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

describe('pathStride', () => {
  it('is 1 while the track fits the budget', () => {
    expect(pathStride(10)).toBe(1);
    expect(pathStride(PATH_SAMPLE_LIMIT)).toBe(1);
  });

  it('thins a whole-match track down to the budget', () => {
    // §10.3 gap 1: ten players × 20 000 frames is megabytes of `d` attribute.
    const stride = pathStride(20_000);
    expect(stride).toBe(Math.ceil(20_000 / PATH_SAMPLE_LIMIT));
    expect(Math.ceil(20_000 / stride)).toBeLessThanOrEqual(PATH_SAMPLE_LIMIT);
  });
});

describe('buildPlayerTracks', () => {
  it('builds one track per player up to the playhead', () => {
    const tracks = buildPlayerTracks(REPLAY_FRAMES, 4);
    expect(tracks.paths.map((path) => path.playerId)).toEqual(['kael', 'sable', 'corvin']);
    expect(tracks.stride).toBe(1);
    expect(tracks.paths[0]?.samples).toHaveLength(5);
    // The trail ends at the playhead, not at the end of the stream.
    expect(tracks.paths[0]?.samples.at(-1)?.tick).toBe(REPLAY_FRAMES[4]?.tick);
  });

  it('keeps the frame at the playhead whatever the stride drops', () => {
    const tracks = buildPlayerTracks(REPLAY_FRAMES, 7, 3);
    expect(tracks.stride).toBeGreaterThan(1);
    expect(tracks.paths[0]?.samples.at(-1)?.tick).toBe(REPLAY_FRAMES[7]?.tick);
  });

  it('carries the side over from the frame and drops a team letter', () => {
    const tracks = buildPlayerTracks(REPLAY_FRAMES, 2);
    expect(tracks.paths.find((path) => path.playerId === 'kael')?.side).toBe('CT');
    expect(tracks.paths.find((path) => path.playerId === 'sable')?.side).toBe('T');
  });

  it('is empty before the first frame', () => {
    expect(buildPlayerTracks(REPLAY_FRAMES, -1)).toEqual({ paths: [], stride: 1, frameCount: 0 });
  });
});

describe('playerMarkers', () => {
  it('draws only the living', () => {
    // Sable dies at index 3 and Corvin at index 6 in the fixture.
    const late = REPLAY_FRAMES[7] ?? null;
    expect(playerMarkers(late).map((marker) => marker.playerId)).toEqual(['kael']);
  });

  it('carries the initial, the health and the weapon of the frame', () => {
    const [first] = playerMarkers(REPLAY_FRAMES[0] ?? null);
    expect(first?.initial).toBe('K');
    expect(first?.health).toBe(78);
    expect(first?.weapon).toBe('ak47');
  });

  it('is empty with no frame', () => {
    expect(playerMarkers(null)).toEqual([]);
  });
});

describe('buildEngagements', () => {
  const events = roundEvents(ANALYSIS, 21);

  it('reads both ends of the axis out of the frame at the kill tick', () => {
    const built = buildEngagements(events, REPLAY_FRAMES);
    expect(built.engagements.map((duel) => duel.id)).toEqual(['e-kill-sable', 'e-kill-corvin']);

    const first = built.engagements[0];
    expect(first?.attacker.playerName).toBe('Kael');
    expect(first?.victim.playerName).toBe('Sable');
    expect(first?.headshot).toBe(true);
    // Two different points, or there is no axis to draw.
    expect(first?.attacker.x).not.toBe(first?.victim.x);
  });

  it('carries 穿墙 through as the layer’s own qualifier', () => {
    const built = buildEngagements(events, REPLAY_FRAMES);
    expect(built.engagements.find((duel) => duel.id === 'e-kill-corvin')?.throughWall).toBe(true);
  });

  it('drops a kill it cannot place, and counts it', () => {
    const frames: readonly ReplayFrameRecord[] = [
      { tick: 149_128, players: [], projectiles: [], bomb: null },
    ];
    const built = buildEngagements(events, frames);
    expect(built.engagements).toHaveLength(0);
    // Two kills in the round; both unplaceable, and the count says so rather
    // than the map quietly drawing fewer axes than the list has rows.
    expect(built.skipped).toBe(2);
  });
});

describe('roundEvents / replayEventRows', () => {
  it('narrows to one round and orders by tick', () => {
    const rows = roundEvents(ANALYSIS, 21);
    expect(rows.every((row) => row.round === 21)).toBe(true);
    expect(rows.map((row) => row.event.tick)).toEqual([149_100, 149_128, 149_256, 149_320]);
  });

  it('lists every round when none is selected', () => {
    expect(roundEvents(ANALYSIS, null)).toHaveLength(ROUND_21_EVENT_COUNT);
    expect(roundEvents(undefined, null)).toEqual([]);
  });

  it('keeps kills and objectives and drops damage', () => {
    const rows = replayEventRows(roundEvents(ANALYSIS, 21));
    expect(rows.map((row) => row.id)).toEqual(['e-kill-sable', 'e-plant', 'e-kill-corvin']);
    expect(rows.map((row) => row.kind)).toEqual(['kill', 'objective', 'kill']);
  });

  it('can be narrowed further by the caller', () => {
    const rows = replayEventRows(roundEvents(ANALYSIS, 21), ['objective']);
    expect(rows.map((row) => row.id)).toEqual(['e-plant']);
  });
});

/** Only round 21 carries events in the fixture. */
const ROUND_21_EVENT_COUNT = 4;

describe('currentEventId', () => {
  const rows = replayEventRows(roundEvents(ANALYSIS, 21));

  it('is the last row at or before the playhead', () => {
    expect(currentEventId(rows, 149_128)).toBe('e-kill-sable');
    expect(currentEventId(rows, 149_300)).toBe('e-plant');
    expect(currentEventId(rows, 999_999)).toBe('e-kill-corvin');
  });

  it('is null before the first row and with no playhead', () => {
    expect(currentEventId(rows, 1)).toBeNull();
    expect(currentEventId(rows, null)).toBeNull();
  });
});

describe('heatSamplesOf / heatFloors', () => {
  it('narrows to the selected round and drops the unattributed points', () => {
    const samples = heatSamplesOf(HEAT_POINTS, 21);
    expect(samples).toHaveLength(4);
    // The point with `round: null` is kept only when no round is selected —
    // 「这一回合的位置」 must not include points that might belong to another.
    expect(heatSamplesOf(HEAT_POINTS, null)).toHaveLength(HEAT_POINTS.length);
  });

  it('reports the floors the cloud actually occupies', () => {
    expect(heatFloors(HEAT_POINTS)).toEqual([0, 1]);
    expect(heatFloors(undefined)).toEqual([]);
  });
});

describe('normaliseSide', () => {
  it('maps the two side spellings and nothing else', () => {
    expect(normaliseSide('CT')).toBe('CT');
    expect(normaliseSide(' t ')).toBe('T');
    // A team letter is not a side: sides swap at the half and the letter does not.
    expect(normaliseSide('A')).toBeUndefined();
    expect(normaliseSide('')).toBeUndefined();
  });
});

describe('playerFocusBounds', () => {
  it('keeps the window where a player fell, and gives the whole map back for a stranger', () => {
    const frame = REPLAY_FRAMES[7]!;
    const dead = frame.players.find((player) => !player.alive)!;
    const [x, y] = dead.position;
    expect(playerFocusBounds(frame, dead.id)).toEqual({
      minimum: { x: x - FOLLOW_HALF_SPAN, y: y - FOLLOW_HALF_SPAN },
      maximum: { x: x + FOLLOW_HALF_SPAN, y: y + FOLLOW_HALF_SPAN },
    });
    expect(playerFocusBounds(frame, 'nobody')).toBeNull();
    expect(playerFocusBounds(null, dead.id)).toBeNull();
  });
});

describe('heightLevel', () => {
  it('ignores uneven ground and names another level', () => {
    expect(heightLevel(LEVEL_HEIGHT, 0)).toBeNull();
    expect(heightLevel(LEVEL_HEIGHT + 1, 0)).toBe('above');
    expect(heightLevel(-LEVEL_HEIGHT - 1, 0)).toBe('below');
  });
});

describe('bombPhase', () => {
  it('names the three states the parser records', () => {
    expect(['planted', 'defused', 'exploded'].map(bombPhase)).toEqual(['planted', 'defused', 'exploded']);
  });
});
