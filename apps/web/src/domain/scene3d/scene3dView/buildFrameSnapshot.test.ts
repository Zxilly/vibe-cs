import { expect, it } from 'vitest';

import { decodeReplayBinary } from '../../../data/replayBinary';
import { fixture, lookPaletteOffset, rewrite } from '../../../data/test/replayBinaryHelpers';
import type { ReplayFrameRecord, ReplayMotion } from '../../../shared/desktop/dto';
import type { ReplayDeathEvent } from '../../../shared/desktop/generated/ReplayDeathEvent';
import { buildFrameSnapshot, type BuildFrameSnapshotParams } from './buildFrameSnapshot';
import { buildRoundDecalBuckets } from './roundEvents';
import { sampleFrames } from './test/scene3dTestHarness';

function snapshotParams(overrides: Partial<BuildFrameSnapshotParams>): BuildFrameSnapshotParams {
  return {
    frames: [],
    tick: 0,
    tickRate: 64,
    mode: 'free',
    bulletTraces: [],
    heDetonations: [],
    dynamicProps: undefined,
    replayEvents: undefined,
    rounds: undefined,
    breakableTransitions: [],
    bombTransitions: [],
    roundDecalBuckets: [],
    roundDecalCache: {},
    cameraSamples: null,
    cameraDiagnostics: null,
    cameraPath: [],
    cameraAspectRatio: null,
    selectedPlayerId: null,
    showPlayers: true,
    showUtilities: true,
    showBomb: true,
    cutaway: false,
    ...overrides,
  };
}

it('uses the recorded map clock before the first smoke and across backward seeks', async () => {
  const { frames, fidelity } = await decodeReplayBinary(fixture());
  const tickRate = fidelity.tick_rate;
  for (const tick of [17.5, 8, 16, 8.25]) {
    const snapshot = buildFrameSnapshot(snapshotParams({ frames, tick, tickRate, showUtilities: false }));
    expect(snapshot.serverTimeSec).toBe((980 + tick - 16) / tickRate);
  }
  expect(buildFrameSnapshot(snapshotParams({ frames: [] })).serverTimeSec).toBeNull();
});

it('keeps the observed ignition tick of each inferno cell after reordering and seeking', () => {
  const a: [number, number, number] = [21, -10, 3];
  const b: [number, number, number] = [19, 6, 3];
  const frames: ReplayFrameRecord[] = [[a], [b, a], [b], [a, b]].map((flames, i) => ({
    ...sampleFrames[0]!,
    tick: 100 + i * 8,
    projectiles: [{
      id: 'fire', kind: 'incendiary', phase: 'effect', active: true, owner_id: null,
      start_tick: 100, end_tick: 400, position: a, radius: 150, masks_vision: false, flames,
    }],
  }));
  const at = (tick: number) => buildFrameSnapshot(snapshotParams({ frames, tick })).utilities[0]?.fireCells;
  expect(at(124)).toEqual([{ position: a, birthSec: 0.375 }, { position: b, birthSec: 0.125 }]);
  expect(at(112)).toEqual([{ position: b, birthSec: 0.125 }, { position: a, birthSec: 0 }]);
  expect(at(100)).toEqual([{ position: a, birthSec: 0 }]);
});

it('passes the sampled CT defuse kit from ARPL to the native player snapshot', async () => {
  const inventory = Buffer.from(JSON.stringify({
    weapons: [{ item: 55, active: false, attributes: [], name: null }],
    glove: null,
    mesh_group_mask: null,
  }));
  const binary = rewrite((payload) => {
    const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
    const firstLook = lookPaletteOffset(payload) + 2;
    const firstInventory = firstLook + 6 + (payload[firstLook + 5] === 1 ? 12 : 0);
    const ctLook = firstInventory + 4 + view.getUint32(firstInventory, true);
    expect(payload[ctLook]).toBe(2);
    expect(payload[ctLook + 5]).toBe(0);
    const ctInventory = ctLook + 6;
    const end = ctInventory + 4 + view.getUint32(ctInventory, true);
    const length = Buffer.alloc(4);
    length.writeUInt32LE(inventory.length);
    return Buffer.concat([payload.subarray(0, ctInventory), length, inventory, payload.subarray(end)]);
  });
  const { frames, fidelity } = await decodeReplayBinary(binary);
  const snapshotAt = (tick: number) => buildFrameSnapshot(snapshotParams({ frames, tick, tickRate: fidelity.tick_rate }));

  const before = snapshotAt(15).players;
  expect(before).toMatchObject([
    { team: 'T', hasDefuser: false },
    { team: 'CT', hasDefuser: true },
  ]);
  expect(before[1]?.inventory).toEqual([]);
  expect(snapshotAt(16).players).toMatchObject([
    { team: 'T', hasDefuser: false },
    { team: 'CT', hasDefuser: false },
  ]);
});

function playerSample(
  tick: number, position: [number, number, number], overrides: Partial<ReplayMotion> = {},
): ReplayFrameRecord {
  const frame = sampleFrames[0]!;
  return {
    ...frame, tick,
    players: [{
      ...frame.players[0]!, position,
      motion: {
        airborne: false, planting: false, defusing: false, flash_remaining: 0, scoped: false,
        zoom_level: 0, fov_override: null, on_ladder: false, silencer_on: null,
        needs_bolt_action: false, pin_pulled: false, throw_strength: null, active_weapon_ammo: null,
        active_weapon_entity: 43, pawn_entity: 123, aim_punch_pitch: 2, aim_punch_yaw: 4,
        view_punch: [0, 2, 4], flash_max_alpha: 0, flash_onset_tick: null,
        eye_offset_z: 64, left_handed: null, viewmodel_fov: null, viewmodel_offset: null,
        weapon_switch_tick: null, weapon_draw_alt: false, weapon_inspect: null, stride_phase: null,
        ...overrides,
      },
    }],
  };
}

it('interpolates forward through a wrapped movement cycle', () => {
  const frames = [playerSample(8, [8, 0, 0], { stride_phase: 61440 }),
    playerSample(16, [16, 0, 0], { stride_phase: 4096 })];
  const at = (tick: number) => buildFrameSnapshot(snapshotParams({ frames, tick })).players[0];
  expect(at(12)?.stridePhase).toBe(0);
  expect(at(14)?.stridePhase).toBe(0.03125);
});

it('starts a flash between world samples on the same pawn without advancing health', () => {
  const a = playerSample(8, [8, 0, 0]);
  const at = (tick: number, pawn = 123) => {
    const b = playerSample(16, [16, 0, 0], {
      flash_onset_tick: 14, flash_max_alpha: 210, flash_remaining: 2, pawn_entity: pawn,
    });
    const frames = [a, { ...b, players: [{ ...b.players[0]!, health: 7 }] }];
    return buildFrameSnapshot(snapshotParams({ frames, tick })).players[0];
  };
  expect(at(13.999)?.flashOnsetTick).toBeNull();
  expect(at(14)).toMatchObject({
    health: a.players[0]!.health, flashOnsetTick: 14, flashRemaining: 2 + 2 / 64, flashMaxAlpha: 210,
  });
  expect(at(15.7)).toMatchObject({ flashRemaining: 2 + 1 / 64, flashDuration: 2 + 2 / 64 });
  expect(at(16)).toMatchObject({ flashRemaining: 2, flashDuration: 2 + 2 / 64 });
  expect(at(15.7, 456)?.flashOnsetTick).toBeNull();
});

it('starts inspection at its packet tick, including after a switch in the same sample interval', () => {
  const a = playerSample(8, [8, 0, 0]);
  const at = (tick: number, overrides: Partial<ReplayMotion>) => {
    const b = playerSample(16, [16, 0, 0], { weapon_inspect: [13, 991], ...overrides });
    return buildFrameSnapshot(snapshotParams({ frames: [a, b], tick })).players[0]?.weaponInspect;
  };
  for (const equipment of [{}, { active_weapon_entity: 55, weapon_switch_tick: 11 }]) {
    expect(at(12.99, equipment)).toBeNull();
    expect(at(13, equipment)).toEqual([13, 991]);
  }
  expect(at(13, { pawn_entity: 456 })).toBeNull();
});

it('switches the active equipment at the packet tick while retaining the sampled health', () => {
  const a = playerSample(8, [8, 0, 0]);
  const b = playerSample(16, [16, 0, 0], { active_weapon_entity: 55, weapon_switch_tick: 11, weapon_draw_alt: true });
  const frames = [a, { ...b, players: [{ ...b.players[0]!, weapon_item: 515, health: 7 }] }];
  const at = (tick: number) => buildFrameSnapshot(snapshotParams({ frames, tick })).players[0];
  expect(at(10.99)).toMatchObject({ activeWeaponEntity: 43, weaponDrawAlt: false });
  expect(at(11)).toMatchObject({ activeWeaponEntity: 55, weaponSwitchTick: 11, weaponDrawAlt: true,
    weaponItemDef: 515, health: a.players[0]!.health });
  expect(at(16)?.health).toBe(7);
});

it('keeps both packet poses across a phase wrap, and stops at a new pawn or round', () => {
  const a = playerSample(8, [8, 0, 0]);
  const b = playerSample(16, [16, 0, 0]);
  const samples = [{ clip: 'run_e_rifle', phase: 65000, weight: 65535 }];
  const next = [{ clip: 'run_e_rifle', phase: 1200, weight: 65535 }];
  const first = {
    samples, jump: [], flinch: [],
    upper_body: [{ clip: 'draw_ak', phase: 2700, weight: 65535 }],
    velocity: null, body_yaw: 179, fire: null,
    aim: { yaw: 32768, pitch: 32577, weapon_drop: 146, crouch: 0 },
  };
  const second = {
    samples: next, jump: [], flinch: [], upper_body: [],
    velocity: null, body_yaw: -179, fire: null,
    aim: { yaw: 32768, pitch: 32399, weapon_drop: 197, crouch: 255 },
  };
  const from = { ...a, players: [{ ...a.players[0]!, pose: first }] };
  const to = { ...b, players: [{ ...b.players[0]!, pose: second }] };
  const frames = [from, to];
  const atMidpoint = buildFrameSnapshot(snapshotParams({ frames, tick: 12 })).players[0];
  expect(atMidpoint?.pose).toEqual({ from: first, to: second, alpha: 0.5, elapsed: 0.0625 });

  const newPawn = playerSample(16, [16, 0, 0], { pawn_entity: 456 });
  const respawn = { ...newPawn, players: [{ ...newPawn.players[0]!, pose: second }] };
  for (const scenario of [
    { frames: [from, respawn], rounds: undefined },
    { frames, rounds: [{ startTick: 0, endTick: 15 }, { startTick: 16, endTick: 32 }] },
  ]) {
    const player = buildFrameSnapshot(snapshotParams({ ...scenario, tick: 12 })).players[0];
    expect(player?.pose).toMatchObject({ from: first, to: null, elapsed: 0 });
  }
});

it('uses recorded velocity through a change of direction between sparse player packets', () => {
  function at(tick: number, vx: number) {
    const frame = playerSample(tick, [50, 16, 3]);
    const pose = {
      samples: [{ clip: 'run_e_rifle', weight: 65535, phase: 0 }],
      jump: [], flinch: [], upper_body: [],
      velocity: [vx, 0, 0] as [number, number, number],
      body_yaw: null,
      aim: null,
      fire: null,
    };
    return { ...frame, players: [{ ...frame.players[0]!, pose }] };
  }
  const frames = [at(8, 96), at(16, -96)];
  const sample = (tick: number) => buildFrameSnapshot(snapshotParams({ frames, tick })).players[0];
  expect(sample(8)).toMatchObject({ position: [50, 16, 3], velocity: [96, 0, 0] });
  expect(sample(14)).toMatchObject({ position: [53, 16, 3], velocity: [0, 0, 0] });
  expect(sample(18)).toMatchObject({ position: [50, 16, 3], velocity: [-96, 0, 0] });
  const sparse = [frames[0]!, playerSample(16, [58, 16, 3])];
  const unpaired = buildFrameSnapshot(snapshotParams({ frames: sparse, tick: 12 }));
  expect(unpaired.players[0]?.position).toEqual([54, 16, 3]);
  const pov = buildFrameSnapshot(snapshotParams({ frames, tick: 12, mode: 'camera' }));
  expect(pov.players[0]).toMatchObject({ position: [52.25, 16, 3], velocity: [48, 0, 0] });

  // Exactly on the next packet, use the old bracket for presentation only.
  const next = { ...frames[1]!, players: [{ ...frames[1]!.players[0]!, health: 7 }] };
  const boundary = buildFrameSnapshot(snapshotParams({ frames: [frames[0]!, next], tick: 16 }));
  expect(boundary.players[0]).toMatchObject({ health: 7, position: [52.25, 16, 3], pose: { alpha: 0.75 } });
  const respawn = { ...next, players: [{ ...next.players[0]!, motion: { ...next.players[0]!.motion!, pawn_entity: 456 } }] };
  const reset = buildFrameSnapshot(snapshotParams({ frames: [frames[0]!, respawn], tick: 16 }));
  expect(reset.players[0]).toMatchObject({ position: [50, 16, 3] });
});

it('samples continuous velocity from curved motion across and within entity frames', () => {
  // A quadratic Y curve has an analytic derivative of 16 * tick in units/sec.
  const frames = [0, 8, 16, 24, 32].map((tick) => playerSample(tick, [tick, tick * tick / 8, 0]));
  const params = snapshotParams({ frames });
  const playerAt = (tick: number) => buildFrameSnapshot({ ...params, tick }).players[0]!;
  for (const tick of [8.5, 10, 12, 14, 15.999, 16, 16.001]) {
    expect(playerAt(tick).velocity).toEqual([expect.closeTo(64), expect.closeTo(16 * tick, 6), 0]);
  }
});

it('interpolates eye height without blending a future kick into the current packet', () => {
  const frames = [
    playerSample(8, [0, 0, 0]),
    playerSample(16, [8, 0, 3], {
      airborne: true, eye_offset_z: 48, aim_punch_pitch: 6, aim_punch_yaw: -2, view_punch: [4, 8, 12],
    }),
  ];
  const params = snapshotParams({ frames });
  expect(buildFrameSnapshot({ ...params, tick: 11.99 }).players[0]?.onGround).toBe(true);
  expect(buildFrameSnapshot({ ...params, tick: 12 }).players[0]).toMatchObject({
    eyeOffsetZ: 56, aimPunch: [2, 4], viewPunch: [0, 2, 4], onGround: false,
  });
});

it('uses only the terminal hull position while the same airborne pawn is still alive', () => {
  const from = playerSample(8, [8, 0, 0], { airborne: true });
  from.players[0]!.pose = {
    samples: [{ clip: 'inair_w_pistol', phase: 0, weight: 65535 }],
    jump: [], flinch: [], upper_body: [],
    velocity: [128, 0, -320], body_yaw: null, aim: null, fire: null,
  };
  const at = (pawn: number, x: number) => {
    const to = playerSample(16, [x, 0, -40], { airborne: true, pawn_entity: pawn });
    const terminal = { ...to, players: [{ ...to.players[0]!, alive: false, health: 0 }] };
    return buildFrameSnapshot(snapshotParams({ frames: [from, terminal], tick: 12 })).players[0]!;
  };
  expect(at(123, 24)).toMatchObject({
    position: [12, 0, -10], alive: true, velocity: [128, 0, -320], pose: { to: null },
  });
  expect(at(456, 24).position).toEqual([8, 0, 0]);
  expect(at(123, 1024).position).toEqual([8, 0, 0]);
});

it('excludes teleport, round change and death samples from interpolation', () => {
  const a = playerSample(8, [8, 0, 0]);
  const b = playerSample(16, [16, 0, 0]);
  const before = playerSample(0, [0, 0, 0]);
  const scenarios = [
    { frames: [before, a, playerSample(16, [1024, 0, 0])], rounds: undefined },
    { frames: [before, a, b], rounds: [{ startTick: 0, endTick: 15 }, { startTick: 16, endTick: 32 }] },
    { frames: [before, a, { ...b, players: [{ ...b.players[0]!, alive: false }] }], rounds: undefined },
  ];
  for (const scenario of scenarios) {
    expect(buildFrameSnapshot(snapshotParams({ ...scenario, tick: 12 })).players[0]).toMatchObject({
      position: [8, 0, 0], velocity: [64, 0, 0],
    });
  }
});

it('retains exact ragdoll evidence for the current round on playback and seeks', () => {
  const death: ReplayDeathEvent = {
    tick: 102, victim_player_id: 'p1', attacker_player_id: 'p2', weapon_item: 7, hitgroup: 1,
    headshot: true, penetrated: 0, noscope: false, throughsmoke: false,
    ragdoll: {
      victim_position: [1, 2, 3], attacker_position: [4, 5, 6], ragdoll_origin: [7, 8, 9],
      ragdoll_velocity: [10, 11, 12], ragdoll_force: [13, 14, 15], force_is_direction: true,
      impact_position: [16, 17, 18], force_bone: 0, death_yaw: 85, death_pose: null, death_frame: null,
    },
  };
  const rounds = [{ startTick: 0, endTick: 99 }, { startTick: 100, endTick: 200 }];
  const replayEvents = { deathEvents: [{ ...death, tick: 180 }, null, death, { ...death, tick: 90 }] };
  const roundDecalBuckets = buildRoundDecalBuckets(rounds, [], [], replayEvents, []);
  const params = snapshotParams({ rounds, replayEvents, roundDecalBuckets });
  const exact = {
    kind: 'kill', tick: 102, victimId: 'p1', attackerId: 'p2', weapon: 'ak47', weaponItemDef: 7, hitgroup: 1, headshot: true,
    victimPosition: [1, 2, 3], attackerPosition: [4, 5, 6], ragdollOrigin: [7, 8, 9],
    ragdollVelocity: [10, 11, 12], ragdollForce: [13, 14, 15], forceIsDirection: true,
    impactPosition: [16, 17, 18], forceBone: 0, deathYaw: 85,
  };
  expect(buildFrameSnapshot({ ...params, tick: 102 }).events).toEqual([exact]);
  expect(buildFrameSnapshot({ ...params, tick: 200 }).events).toHaveLength(2);
  const backwardSeek = buildFrameSnapshot({ ...params, tick: 150, seekRevision: 1 });
  expect(backwardSeek.events).toEqual([exact]);
  expect(backwardSeek.roundDecalEvents?.[0]).toBe(backwardSeek.events?.[0]);
  expect(buildFrameSnapshot({ ...params, tick: 101 }).events).toEqual([]);
});

it('reads eye knots on spectator time and a recoil step on the live clock', () => {
  const a = playerSample(8, [0, 0, 0]);
  const b = playerSample(16, [8, 0, 0]);
  for (const f of [a, b]) {
    f.players[0]!.pose = { samples: [{ clip: 'run_e_rifle', phase: 26, weight: 65535 }], jump: [], flinch: [], upper_body: [], velocity: [64, 0, 0], body_yaw: null, aim: null, fire: null };
  }
  a.players[0]!.view = {
    eyes: [{ offset: 2, position: [1, 1, 0], eye_z: 57, pitch: 3, yaw: 2 }],
    kicks: [
      { time: 0, angles: [0, 0, 0, 0, 0] },
      { time: 1024, angles: [0, 0, 0, 0, 0] },
      { time: 1024, angles: [-1, -2, -3, -4, 0] },
      { time: 1280, angles: [0, 0, 0, 0, 0] },
    ],
  };
  const params = snapshotParams({ frames: [a, b] });
  const sample = (tick: number) => buildFrameSnapshot({ ...params, tick }).players[0]!;
  expect(sample(11.999).aimPunch).toEqual([0, 0]);
  expect(sample(12)).toMatchObject({
    position: [1, 1, 0], pitch: 3, yaw: 2, eyeOffsetZ: 57, aimPunch: [-1, -2], viewPunch: [-3, -4, 0],
  });
  expect(sample(12.5).viewPunch).toEqual([-1.5, -2, 0]);
});

it('skips the same observer packet as a 60 fps capture when seeking across a double tick', () => {
  const frames = [playerSample(108, [0, 0, 0]), playerSample(116, [8, 0, 0])];
  for (const f of frames) {
    f.players[0]!.pose = { samples: [{ clip: 'run_e_rifle', phase: 26, weight: 65535 }], jump: [], flinch: [], upper_body: [], velocity: [64, 0, 0], body_yaw: null, aim: null, fire: null };
  }
  frames[0]!.players[0]!.view = {
    eyes: [
      { offset: 5, position: [4, 1, 0], eye_z: 62, pitch: 2, yaw: 10 },
      { offset: 6, position: [5, 2, 0], eye_z: 63, pitch: 3, yaw: 11 },
      { offset: 7, position: [8, 5, 0], eye_z: 64, pitch: 4, yaw: 18 },
    ],
    kicks: [],
  };
  const params = { ...snapshotParams({ frames }), tick: 116 };
  const sample = (startTick: number, fps: number) =>
    buildFrameSnapshot({ ...params, shot: { startTick, fps, pov: null } }).players[0]!;
  expect(sample(100, 60)).toMatchObject({ position: [6, 3, 0], yaw: 14, eyeOffsetZ: 63 });
  expect(sample(116, 60).position).toEqual([5, 2, 0]);
  expect(sample(100, 120).position).toEqual([5, 2, 0]);
});
