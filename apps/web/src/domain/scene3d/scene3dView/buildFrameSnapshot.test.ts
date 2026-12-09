import { expect, it } from 'vitest';

import { decodeReplayBinary } from '../../../data/replayBinary';
import { lookPaletteOffset, rewrite } from '../../../data/test/replayBinaryHelpers';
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
    droppedWeaponSchedules: [],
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
        eye_offset_z: 64, left_handed: null, viewmodel_fov: null,
        ...overrides,
      },
    }],
  };
}

it('samples continuous velocity from curved motion across and within entity frames', () => {
  // A quadratic Y curve has an analytic derivative of 16 * tick in units/sec.
  const frames = [0, 8, 16, 24, 32].map((tick) => playerSample(tick, [tick, tick * tick / 8, 0]));
  const params = snapshotParams({ frames });
  const playerAt = (tick: number) => buildFrameSnapshot({ ...params, tick }).players[0]!;
  for (const tick of [8.5, 10, 12, 14, 15.999, 16, 16.001]) {
    expect(playerAt(tick).velocity).toEqual([expect.closeTo(64), expect.closeTo(16 * tick, 6), 0]);
  }
});

it('interpolates eye height and both punch vectors and switches the airborne bit within the cell', () => {
  const frames = [
    playerSample(8, [0, 0, 0]),
    playerSample(16, [8, 0, 3], {
      airborne: true, eye_offset_z: 48, aim_punch_pitch: 6, aim_punch_yaw: -2, view_punch: [4, 8, 12],
    }),
  ];
  const params = snapshotParams({ frames });
  expect(buildFrameSnapshot({ ...params, tick: 11.99 }).players[0]?.onGround).toBe(true);
  expect(buildFrameSnapshot({ ...params, tick: 12 }).players[0]).toMatchObject({
    eyeOffsetZ: 56, aimPunch: [4, 1], viewPunch: [2, 5, 8], onGround: false,
  });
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
